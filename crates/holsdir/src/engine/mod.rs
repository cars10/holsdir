//! The download engine: a single scheduler task decides what runs, per-file tasks move bytes.
//!
//! Every state change is written to SQLite first and then announced on the event bus.

mod accounts;
mod bucket;
mod edit;
mod error;
pub mod extract;
mod guard;
mod hooks;
pub mod http;
mod intake;
pub mod organize;
mod package;
mod router;
mod scheduler;
mod transfer;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use crate::Settings;
use crate::db::packages as db;
use crate::db::vault::Vault;
use crate::events::{Bus, Event};
use crate::model::{FileStatus, LogLevel, PackageView};
use holsdir_hosters::Registry;
use sqlx::SqlitePool;
use tokio::sync::{mpsc, oneshot};

pub use accounts::{AccountInput, AccountPatch};
pub use bucket::Bucket;
pub use error::DlError;
pub use intake::{Intake, IntakeResult, IntakeView, Rejected, Started};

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

/// Everything the engine needs besides the database and the bus.
pub struct EngineConfig {
    /// Download folder until one is set in the settings.
    pub download_dir: PathBuf,
    pub registry: Registry,
    pub vault: Vault,
    /// JDownloader's DLC key service; overridable for tests.
    pub dlc_service: String,
    /// 7-Zip for extraction; `None` disables extraction.
    pub sevenzip: Option<extract::sevenzip::SevenZip>,
    /// MediaInfo for quality tags when organizing; `None` = tags from the release name only.
    pub mediainfo: Option<organize::probe::Probe>,
    /// Metadata services; overridable for tests.
    pub tvmaze_url: String,
    pub tmdb_url: String,
}

impl EngineConfig {
    pub fn new(download_dir: PathBuf, vault: Vault) -> Self {
        Self {
            download_dir,
            registry: holsdir_hosters::registry(),
            vault,
            dlc_service: holsdir_hosters::dlc::SERVICE_URL.into(),
            sevenzip: extract::sevenzip::SevenZip::find(),
            mediainfo: organize::probe::Probe::find(),
            tvmaze_url: organize::lookup::TVMAZE_URL.into(),
            tmdb_url: organize::lookup::TMDB_URL.into(),
        }
    }
}

enum Cmd {
    Wake,
    SettingsChanged,
    Pause(String, oneshot::Sender<()>),
    Remove {
        id: String,
        delete_files: bool,
        reply: oneshot::Sender<bool>,
    },
    Redownload {
        id: String,
        start: bool,
        reply: oneshot::Sender<bool>,
    },
    Shutdown(oneshot::Sender<()>),
}

pub(crate) struct Inner {
    db: SqlitePool,
    bus: Bus,
    client: reqwest::Client,
    ctx: holsdir_hosters::Ctx,
    registry: Registry,
    vault: Vault,
    dlc_service: String,
    default_download_dir: PathBuf,
    settings: RwLock<Settings>,
    /// Serializes settings writes: read, merge, validate and save happen as one step, so two
    /// concurrent patches can't overwrite each other's fields.
    settings_write: tokio::sync::Mutex<()>,
    cmd: mpsc::UnboundedSender<Cmd>,
    global_bucket: Arc<Bucket>,
    hoster_buckets: Mutex<HashMap<String, Arc<Bucket>>>,
    router: router::RouterState,
    sevenzip: Option<extract::sevenzip::SevenZip>,
    extract: extract::ExtractState,
    mediainfo: Option<organize::probe::Probe>,
    tvmaze_url: String,
    tmdb_url: String,
    organize: organize::OrganizeState,
    /// Files whose link check runs; they don't start until it's done.
    checking: Mutex<HashSet<String>>,
    /// Intakes still collecting links, for the snapshot.
    intakes: Mutex<HashMap<String, IntakeView>>,
}

impl Inner {
    fn incomplete_dir(&self) -> PathBuf {
        self.download_dir().join(".incomplete")
    }

    /// The configured download folder, or the default.
    fn download_dir(&self) -> PathBuf {
        download_dir(&self.settings(), &self.default_download_dir)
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

    async fn emit_file(&self, id: &str) {
        if let Ok(Some(file)) = db::get_file(&self.db, id).await {
            self.bus.send(Event::File { file });
        }
    }

    async fn emit_package(&self, id: &str) {
        if let Ok(Some(package)) = db::get_package(&self.db, id).await {
            self.bus.send(Event::Package { package });
        }
    }

    async fn emit_account(&self, id: &str) {
        if let Ok(Some(account)) = crate::db::accounts::get(&self.db, id).await {
            self.bus.send(Event::Account { account });
        }
    }

    fn wake(&self) {
        let _ = self.cmd.send(Cmd::Wake);
    }

    /// Where the package's files are right now.
    fn package_dir(&self, p: &PackageView) -> PathBuf {
        match p.finished_at {
            // Recorded when it finished; the download folder may have changed since.
            Some(_) => p
                .download_path
                .as_ref()
                .map(PathBuf::from)
                .filter(|d| d.exists())
                .unwrap_or_else(|| self.download_dir().join(&p.dir_name)),
            None => self.incomplete_dir().join(&p.dir_name),
        }
    }

    /// Where the package's archives are extracted to.
    fn extract_dir(&self, p: &PackageView) -> PathBuf {
        match self.settings().extract_dir {
            Some(d) => PathBuf::from(d).join(&p.dir_name),
            None => self.package_dir(p),
        }
    }

    /// The package folder holsdir made and may delete; unlike `package_dir`, never a guess.
    fn own_dir(&self, p: &PackageView) -> Option<PathBuf> {
        match p.finished_at {
            Some(_) if p.folder_removed => None,
            Some(_) => p.download_path.as_ref().map(PathBuf::from),
            None => Some(self.incomplete_dir().join(&p.dir_name)),
        }
    }

    /// Folders that hold the user's things, or all packages: never deleted, nor anything above.
    fn protected_dirs(&self) -> Vec<PathBuf> {
        let s = self.settings();
        let mut v = vec![
            self.download_dir(),
            self.incomplete_dir(),
            self.download_dir().join(".trash"),
            self.default_download_dir.clone(),
        ];
        v.extend(s.extract_dir.map(PathBuf::from));
        v.extend(s.media_dir.map(PathBuf::from));
        v.extend(std::env::var_os("HOME").map(PathBuf::from));
        v
    }

    /// Whether `dir` passes the guard as a folder of package `p`.
    fn may_remove(&self, dir: &Path, p: &PackageView) -> bool {
        guard::may_remove(dir, &p.dir_name, &self.protected_dirs())
    }

    /// `remove_dir_all`, but only for a folder of package `p`; anything else is refused and logged.
    async fn remove_package_dir(&self, dir: &Path, p: &PackageView) -> std::io::Result<()> {
        if !self.may_remove(dir, p) {
            tracing::error!(package = p.id, "refusing to delete {}", dir.display());
            self.log(
                Some(&p.id),
                LogLevel::Error,
                &format!(
                    "refused to delete {}: not this package's folder",
                    dir.display()
                ),
            )
            .await;
            return Err(std::io::Error::other("not this package's folder"));
        }
        match tokio::fs::remove_dir_all(dir).await {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }

    async fn log(&self, package_id: Option<&str>, level: LogLevel, message: &str) {
        if let Err(err) = crate::db::log::add(&self.db, package_id, level, message).await {
            tracing::warn!("writing package log: {err}");
        }
    }
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    /// Recovers state from the database and starts the scheduler and account checks.
    pub async fn start(db: SqlitePool, bus: Bus, cfg: EngineConfig) -> Result<Self, EngineError> {
        db::reset_running(&db).await?;
        crate::db::archives::reset_running(&db).await?;
        db::reset_organizing(&db).await?;
        if cfg.sevenzip.is_none() {
            tracing::warn!("7-Zip (7zz or 7z) not found in PATH: archives won't be extracted");
        }
        if cfg.mediainfo.is_none() {
            tracing::warn!(
                "mediainfo not found in PATH: quality tags come from release names only"
            );
        }
        let settings = crate::db::settings::load(&db).await?;
        let download_dir = download_dir(&settings, &cfg.download_dir);
        // Not fatal: the folder can be fixed in the settings once the UI is up.
        if let Err(e) = tokio::fs::create_dir_all(download_dir.join(".incomplete")).await {
            tracing::error!("download folder {}: {e}", download_dir.display());
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            db,
            bus,
            client: http::client(),
            ctx: holsdir_hosters::Ctx::new(),
            registry: cfg.registry,
            vault: cfg.vault,
            dlc_service: cfg.dlc_service,
            default_download_dir: cfg.download_dir,
            global_bucket: Arc::new(Bucket::new(settings.speed_limit_kib * 1024)),
            settings: RwLock::new(settings),
            settings_write: tokio::sync::Mutex::default(),
            cmd: tx,
            hoster_buckets: Mutex::default(),
            router: router::RouterState::default(),
            sevenzip: cfg.sevenzip,
            extract: extract::ExtractState::default(),
            mediainfo: cfg.mediainfo,
            tvmaze_url: cfg.tvmaze_url,
            tmdb_url: cfg.tmdb_url,
            organize: organize::OrganizeState::default(),
            checking: Mutex::default(),
            intakes: Mutex::default(),
        });
        tokio::spawn(scheduler::Scheduler::new(inner.clone()).run(rx));
        tokio::spawn(accounts::check_loop(Arc::downgrade(&inner)));
        tokio::spawn(extract::worker(Arc::downgrade(&inner)));
        tokio::spawn(organize::worker(Arc::downgrade(&inner)));
        let engine = Self { inner };
        engine.inner.wake();
        Ok(engine)
    }

    /// Sends a command to the scheduler and waits for its reply.
    async fn request<T>(
        &self,
        cmd: impl FnOnce(oneshot::Sender<T>) -> Cmd,
    ) -> Result<T, EngineError> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .cmd
            .send(cmd(tx))
            .map_err(|_| EngineError::Stopped)?;
        rx.await.map_err(|_| EngineError::Stopped)
    }

    pub fn bus(&self) -> &Bus {
        &self.inner.bus
    }

    pub fn registry(&self) -> &Registry {
        &self.inner.registry
    }

    pub fn settings(&self) -> Settings {
        self.inner.settings()
    }

    pub async fn update_settings(&self, settings: Settings) -> Result<Settings, EngineError> {
        self.modify_settings(|_| Ok(settings)).await
    }

    /// Builds new settings from the current ones and saves them, holding the write lock
    /// throughout so a concurrent change can't be lost in between.
    pub async fn modify_settings(
        &self,
        change: impl FnOnce(Settings) -> Result<Settings, EngineError>,
    ) -> Result<Settings, EngineError> {
        let _write = self.inner.settings_write.lock().await;
        let settings = change(self.inner.settings())?;
        settings.validate().map_err(EngineError::Invalid)?;
        if settings.download_dir != self.inner.settings().download_dir {
            self.check_download_dir(&settings).await?;
        }
        crate::db::settings::save(&self.inner.db, &settings).await?;
        *self.inner.settings.write().unwrap() = settings.clone();
        self.inner
            .cmd
            .send(Cmd::SettingsChanged)
            .map_err(|_| EngineError::Stopped)?;
        Ok(settings)
    }

    /// A new download folder must be usable, and no partial download may be left behind in the
    /// old one.
    async fn check_download_dir(&self, settings: &Settings) -> Result<(), EngineError> {
        let busy = self.packages().await?.into_iter().any(|p| {
            !p.staged
                && p.finished_at.is_none()
                && p.files
                    .iter()
                    .any(|f| f.bytes_done > 0 || f.status == FileStatus::Downloading)
        });
        if busy {
            return Err(EngineError::Invalid(
                "finish or remove the downloads in progress before changing the download folder"
                    .into(),
            ));
        }
        let dir = download_dir(settings, &self.inner.default_download_dir);
        tokio::fs::create_dir_all(dir.join(".incomplete"))
            .await
            .map_err(|e| EngineError::Invalid(format!("download folder {}: {e}", dir.display())))
    }

    /// Where finished downloads go right now.
    pub fn download_dir(&self) -> PathBuf {
        self.inner.download_dir()
    }

    pub async fn packages(&self) -> Result<Vec<PackageView>, EngineError> {
        Ok(db::list_packages(&self.inner.db).await?)
    }

    pub async fn package(&self, id: &str) -> Result<PackageView, EngineError> {
        db::get_package(&self.inner.db, id)
            .await?
            .ok_or(EngineError::NotFound)
    }

    pub async fn snapshot(&self) -> Result<Event, EngineError> {
        Ok(Event::Snapshot {
            packages: self.packages().await?,
            paused: self.settings().paused,
            accounts: self.accounts().await?,
            intakes: self
                .inner
                .intakes
                .lock()
                .unwrap()
                .values()
                .cloned()
                .collect(),
        })
    }

    /// Moves a staged package into the download list; with `start` false its files wait paused.
    pub async fn confirm_package(&self, id: &str, start: bool) -> Result<(), EngineError> {
        if !start {
            if !self.package(id).await?.staged {
                return Err(EngineError::Invalid("package is not staged".into()));
            }
            // Paused before unstaging, so the scheduler never sees them queued.
            let ids = db::transition_package_files(
                &self.inner.db,
                id,
                &[FileStatus::Queued],
                FileStatus::Paused,
            )
            .await?;
            for file in ids {
                self.inner.emit_file(&file).await;
            }
        }
        if !db::confirm_package(&self.inner.db, id).await? {
            self.package(id).await?;
            return Err(EngineError::Invalid("package is not staged".into()));
        }
        self.inner.emit_package(id).await;
        if let Ok(p) = self.package(id).await {
            hooks::fire(&self.inner, "package_queued", Some(&p), &[]);
        }
        self.inner.wake();
        Ok(())
    }

    pub async fn rename_package(&self, id: &str, name: &str) -> Result<(), EngineError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(EngineError::Invalid("name must not be empty".into()));
        }
        let p = self.package(id).await?;
        db::rename_package(&self.inner.db, id, name).await?;
        // Nothing on disk yet: the download folder follows the new name.
        let base = http::sanitize(name);
        if p.staged && base != p.dir_name {
            let dir_name = self.unique_dir_name(&base).await?;
            db::set_dir_name(&self.inner.db, id, &dir_name).await?;
        }
        self.inner.emit_package(id).await;
        Ok(())
    }

    /// Sets the package's archive password; a new one also joins the saved password list.
    pub async fn set_password(&self, id: &str, password: Option<&str>) -> Result<(), EngineError> {
        let password = password.map(str::trim).filter(|p| !p.is_empty());
        if !db::set_package_password(&self.inner.db, id, password).await? {
            return Err(EngineError::NotFound);
        }
        if let Some(pw) = password {
            crate::db::archives::add_password(&self.inner.db, pw).await?;
        }
        self.inner.emit_package(id).await;
        Ok(())
    }

    /// Stops the package's downloads; they keep their progress.
    pub async fn pause_package(&self, id: &str) -> Result<(), EngineError> {
        self.package(id).await?;
        self.request(|reply| Cmd::Pause(id.to_string(), reply))
            .await
    }

    /// Queues paused and failed files again (failed ones start with a fresh retry budget).
    pub async fn resume_package(&self, id: &str) -> Result<(), EngineError> {
        self.package(id).await?;
        let from = [FileStatus::Paused, FileStatus::Failed];
        for file in
            db::transition_package_files(&self.inner.db, id, &from, FileStatus::Queued).await?
        {
            self.inner.emit_file(&file).await;
        }
        self.inner.wake();
        Ok(())
    }

    pub async fn set_priority(&self, id: &str, priority: i64) -> Result<(), EngineError> {
        if !db::set_package_priority(&self.inner.db, id, priority).await? {
            return Err(EngineError::NotFound);
        }
        self.inner.emit_package(id).await;
        self.inner.wake();
        Ok(())
    }

    /// Removes the package; with `delete_files` also its directory on disk.
    pub async fn remove_package(&self, id: &str, delete_files: bool) -> Result<(), EngineError> {
        let removed = self
            .request(|reply| Cmd::Remove {
                id: id.to_string(),
                delete_files,
                reply,
            })
            .await?;
        removed.then_some(()).ok_or(EngineError::NotFound)
    }

    /// Deletes the package's files on disk and downloads everything again from scratch.
    /// With `start` false the reset package waits paused.
    pub async fn redownload_package(&self, id: &str, start: bool) -> Result<(), EngineError> {
        let p = self.package(id).await?;
        if p.staged {
            return Err(EngineError::Invalid("package is not confirmed yet".into()));
        }
        // shortcut: an extraction starting right after this check isn't stopped; add an extractor cancel if that bites.
        if p.archives
            .iter()
            .any(|a| a.status == crate::model::ArchiveStatus::Extracting)
        {
            return Err(EngineError::Invalid(
                "wait for the extraction to finish".into(),
            ));
        }
        let reset = self
            .request(|reply| Cmd::Redownload {
                id: id.to_string(),
                start,
                reply,
            })
            .await?;
        reset.then_some(()).ok_or(EngineError::NotFound)
    }

    /// Extracts now: retries failed or password-blocked archives (optionally with a new
    /// password) and extracts archives that were skipped, even if extraction is off.
    pub async fn retry_extraction(
        &self,
        id: &str,
        password: Option<&str>,
    ) -> Result<(), EngineError> {
        let p = self.package(id).await?;
        if p.staged {
            return Err(EngineError::Invalid("package is not confirmed yet".into()));
        }
        if self.inner.sevenzip.is_none() {
            return Err(EngineError::Invalid(
                "7-Zip was not found on the server".into(),
            ));
        }
        if let Some(pw) = password.map(str::trim).filter(|p| !p.is_empty()) {
            db::set_package_password(&self.inner.db, id, Some(pw)).await?;
            crate::db::archives::add_password(&self.inner.db, pw).await?;
        }
        let retried = crate::db::archives::retry_package(&self.inner.db, id).await?;
        let new = extract::register(&self.inner, &p, true).await;
        if retried == 0 && new == 0 {
            return Err(EngineError::Invalid(
                "nothing to extract: no archives, still downloading, or extracted already".into(),
            ));
        }
        // An organize run before extracting found no videos; it runs again once extracted.
        db::clear_empty_organize(&self.inner.db, id).await?;
        self.inner.emit_package(id).await;
        self.inner.extract.notify.notify_one();
        Ok(())
    }

    pub async fn passwords(&self) -> Result<Vec<String>, EngineError> {
        Ok(crate::db::archives::passwords(&self.inner.db).await?)
    }

    pub async fn set_passwords(&self, list: Vec<String>) -> Result<Vec<String>, EngineError> {
        let mut seen = HashSet::new();
        let clean: Vec<String> = list
            .iter()
            .map(|p| p.trim())
            .filter(|p| !p.is_empty() && seen.insert(*p))
            .map(String::from)
            .collect();
        crate::db::archives::set_passwords(&self.inner.db, &clean).await?;
        self.passwords().await
    }

    pub async fn log(
        &self,
        package_id: Option<&str>,
        limit: i64,
    ) -> Result<Vec<crate::model::LogEntry>, EngineError> {
        Ok(crate::db::log::list(&self.inner.db, package_id, limit.clamp(1, 1000)).await?)
    }

    /// Organizes a finished package now (again, if it was organized before).
    pub async fn organize_package(&self, id: &str) -> Result<(), EngineError> {
        let p = self.package(id).await?;
        if p.finished_at.is_none() {
            return Err(EngineError::Invalid("package isn't finished yet".into()));
        }
        if !db::queue_organize(&self.inner.db, id, true).await? {
            return Err(EngineError::Invalid("package is being organized".into()));
        }
        self.inner.emit_package(id).await;
        self.inner.organize.notify.notify_one();
        Ok(())
    }

    /// Per-package override of the `extract` setting; None follows the setting.
    pub async fn set_extract(&self, id: &str, extract: Option<bool>) -> Result<(), EngineError> {
        if !db::set_package_extract(&self.inner.db, id, extract).await? {
            return Err(EngineError::NotFound);
        }
        self.inner.emit_package(id).await;
        Ok(())
    }

    /// Per-package override of the `organize` setting; None follows the setting.
    pub async fn set_organize(&self, id: &str, organize: Option<bool>) -> Result<(), EngineError> {
        if !db::set_package_organize(&self.inner.db, id, organize).await? {
            return Err(EngineError::NotFound);
        }
        self.inner.emit_package(id).await;
        Ok(())
    }

    /// The MediaInfo binary in use, if any.
    pub fn mediainfo(&self) -> Option<String> {
        self.inner
            .mediainfo
            .as_ref()
            .map(|t| t.path.display().to_string())
    }

    /// The 7-Zip binary in use, if any.
    pub fn extractor(&self) -> Option<String> {
        self.inner
            .sevenzip
            .as_ref()
            .map(|t| t.path.display().to_string())
    }

    /// Stops all transfers, saving their progress, and ends the scheduler.
    pub async fn shutdown(&self) {
        // Already stopped is fine.
        let _ = self.request(Cmd::Shutdown).await;
    }
}

fn download_dir(settings: &Settings, default: &Path) -> PathBuf {
    settings
        .download_dir
        .as_deref()
        .map_or_else(|| default.to_path_buf(), PathBuf::from)
}

async fn exists(p: &Path) -> bool {
    tokio::fs::try_exists(p).await.unwrap_or(false)
}
