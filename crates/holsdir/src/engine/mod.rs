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
mod human;
mod intake;
mod links;
pub mod organize;
mod package;
mod router;
mod scheduler;
mod transfer;
mod verify;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use crate::Settings;
use crate::db::packages as db;
use crate::db::vault::Vault;
use crate::events::{Bus, Event};
use crate::model::{FileStatus, LogLevel, OrganizeStatus, PackageView};
use holsdir_hosters::Registry;
use sqlx::SqlitePool;
use tokio::sync::{mpsc, oneshot};

pub use accounts::{AccountInput, AccountPatch};
pub use bucket::Bucket;
pub use error::DlError;
pub use intake::{Intake, IntakeResult, IntakeView, Rejected, Started};

/// Package folders on their way out (see `discard_package_dir`); leftovers of a crash are
/// deleted at startup.
const DISCARD_PREFIX: &str = ".holsdir-discard-";

/// Deletes what a crash left of `discard_package_dir`: only our own prefixed folders, only
/// directly in the download folders.
async fn sweep_discarded(dirs: Vec<PathBuf>) {
    for dir in dirs {
        let Ok(mut rd) = tokio::fs::read_dir(&dir).await else {
            continue;
        };
        while let Ok(Some(entry)) = rd.next_entry().await {
            let ours = entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(DISCARD_PREFIX));
            let is_dir = entry.file_type().await.is_ok_and(|t| t.is_dir());
            if ours && is_dir {
                let _ = tokio::fs::remove_dir_all(entry.path()).await;
            }
        }
    }
}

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
    /// Bytes a package may always unpack to (see `extract::allowance`); overridable for tests.
    pub extract_always_allowed: u64,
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
            extract_always_allowed: extract::ALWAYS_ALLOWED,
            mediainfo: organize::probe::Probe::find(),
            tvmaze_url: organize::lookup::TVMAZE_URL.into(),
            tmdb_url: organize::lookup::TMDB_URL.into(),
        }
        .demo()
    }

    /// Demo builds read invented shows from a stub server instead of TVmaze.
    fn demo(self) -> Self {
        #[cfg(feature = "demo")]
        if let Ok(url) = std::env::var("HOLSDIR_DEMO_TVMAZE") {
            return Self {
                tvmaze_url: url,
                ..self
            };
        }
        self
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
    Link {
        id: String,
        action: links::LinkAction,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    /// Queues the package's paused and failed files again.
    Resume(String, oneshot::Sender<Result<(), EngineError>>),
    /// Finishes the package with what is there; replies whether it did.
    Finish(String, oneshot::Sender<bool>),
    /// A link check found links of the package offline: maybe nothing is left to download.
    Settled(String),
    /// An extraction of the package ended.
    Extracted(String),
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
    /// Held from picking a free package folder name until it's stored.
    dir_names: tokio::sync::Mutex<()>,
    /// Held while reading what an event carries and sending it: two tasks announcing the same
    /// thing could otherwise send the older state last, and clients would keep it.
    emitting: tokio::sync::Mutex<()>,
    cmd: mpsc::UnboundedSender<Cmd>,
    /// A `Wake` is on its way: link checks send one per link, and each makes the scheduler read
    /// the whole queue.
    woken: AtomicBool,
    global_bucket: Arc<Bucket>,
    hoster_buckets: Mutex<HashMap<String, Arc<Bucket>>>,
    router: router::RouterState,
    sevenzip: Option<extract::sevenzip::SevenZip>,
    extract_always_allowed: u64,
    extract: extract::ExtractState,
    mediainfo: Option<organize::probe::Probe>,
    tvmaze_url: String,
    tmdb_url: String,
    organize: organize::OrganizeState,
    /// Files whose link check runs; they don't start until it's done.
    checking: Mutex<HashSet<String>>,
    /// Per package, see `verify::Turn`.
    verify_turns: Mutex<HashMap<String, std::sync::Weak<tokio::sync::RwLock<()>>>>,
    /// Intakes still collecting links, for the snapshot.
    intakes: Mutex<HashMap<String, IntakeView>>,
    /// Bytes/s across all downloads, as of the scheduler's last tick.
    speed: AtomicU64,
}

impl Inner {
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

    // Without a listener these read nothing. One that subscribes right after the check gets the
    // change from its snapshot: it was stored before it is announced.

    async fn emit_file(&self, id: &str) {
        if !self.bus.has_listeners() {
            return;
        }
        let _emitting = self.emitting.lock().await;
        if let Ok(Some(file)) = db::get_file(&self.db, id).await {
            self.bus.send(Event::File { file });
        }
    }

    async fn emit_package(&self, id: &str) {
        if !self.bus.has_listeners() {
            return;
        }
        let _emitting = self.emitting.lock().await;
        if let Ok(Some(package)) = db::get_package(&self.db, id).await {
            self.bus.send(Event::Package { package });
        }
    }

    async fn emit_account(&self, id: &str) {
        let _emitting = self.emitting.lock().await;
        if let Ok(Some(account)) = crate::db::accounts::get(&self.db, id).await {
            self.bus.send(Event::Account { account });
        }
    }

    /// Announces a removal, after the rows are gone: never before an event that still read them.
    async fn emit_removed(&self, event: Event) {
        let _emitting = self.emitting.lock().await;
        self.bus.send(event);
    }

    fn wake(&self) {
        if !self.woken.swap(true, Ordering::SeqCst) {
            let _ = self.cmd.send(Cmd::Wake);
        }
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
            None => self.download_dir().join(&p.dir_name),
        }
    }

    /// Where the package's archives are extracted to. A separate folder, once claimed, is the
    /// recorded one: finishing may rename the package folder, and settings may change.
    fn extract_dir(&self, p: &PackageView) -> PathBuf {
        if let Some(path) = &p.extract_path {
            return PathBuf::from(path);
        }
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
            None => Some(self.download_dir().join(&p.dir_name)),
        }
    }

    /// Folders that hold all packages or the user's things: never deleted, nor anything above.
    fn protected_dirs(&self) -> Vec<PathBuf> {
        let s = self.settings();
        let mut v = vec![
            self.download_dir(),
            self.download_dir().join(".trash"),
            self.default_download_dir.clone(),
        ];
        v.extend(s.extract_dir.map(PathBuf::from));
        v.extend(std::env::var_os("HOME").map(PathBuf::from));
        v
    }

    /// The media libraries: nothing in them is ever deleted, whatever else the settings say.
    fn untouchable_dirs(&self) -> Vec<PathBuf> {
        let s = self.settings();
        s.libraries()
            .into_iter()
            .filter_map(|(_, d, _)| d.map(PathBuf::from))
            .collect()
    }

    /// Whether `dir` passes the guard as a folder of package `p`: named like the package, or
    /// its recorded extraction folder (which keeps its name when the package folder is renamed;
    /// `package_roots` checks it carries our marker).
    fn may_remove(&self, dir: &Path, p: &PackageView) -> bool {
        let (protected, untouchable) = (self.protected_dirs(), self.untouchable_dirs());
        let fence = guard::Fence {
            protected: &protected,
            untouchable: &untouchable,
        };
        let name = if p.extract_path.as_deref().map(Path::new) == Some(dir) {
            dir.file_name().and_then(|n| n.to_str()).unwrap_or("")
        } else {
            p.dir_name.as_str()
        };
        guard::may_remove(dir, name, &fence)
    }

    /// The folders whose contents are package `p`'s: its download folder and its extraction
    /// folder if that is a separate one we created. Only those that pass the guard.
    async fn package_roots(&self, p: &PackageView) -> Vec<PathBuf> {
        // Not `<download dir>/<dir_name>` once finished: the download folder may have changed.
        let mut roots: Vec<PathBuf> = self.own_dir(p).into_iter().collect();
        // Unfinished, the folder is only ours if the download claimed it: a user's folder by
        // that name may sit in the download folder.
        if p.finished_at.is_none() {
            let mut claimed = Vec::new();
            for r in roots {
                if guard::owns(&r, &p.id).await {
                    claimed.push(r);
                }
            }
            roots = claimed;
        }
        let extracted = self.extract_dir(p);
        if guard::owns(&extracted, &p.id).await {
            roots.push(extracted);
        }
        roots.dedup();
        roots.retain(|r| self.may_remove(r, p));
        roots
    }

    /// Whether the file at `path` is package `p`'s to delete or move away.
    async fn owns_file(&self, p: &PackageView, path: &Path) -> bool {
        let roots = self.package_roots(p).await;
        let (protected, untouchable) = (self.protected_dirs(), self.untouchable_dirs());
        let fence = guard::Fence {
            protected: &protected,
            untouchable: &untouchable,
        };
        guard::may_remove_file(path, &roots, &fence)
    }

    /// Deletes one file of package `p`; refused (and logged) unless it is inside one of the
    /// package's folders. A file that is gone already is fine.
    async fn remove_package_file(&self, p: &PackageView, path: &Path) -> std::io::Result<()> {
        if tokio::fs::symlink_metadata(path).await.is_err() {
            return Ok(());
        }
        if !self.owns_file(p, path).await {
            return Err(self.refused(p, path).await);
        }
        match tokio::fs::remove_file(path).await {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }

    async fn refused(&self, p: &PackageView, path: &Path) -> std::io::Error {
        self.log(
            Some(&p.id),
            LogLevel::Error,
            &format!("refused to delete {}: not this package's", path.display()),
        )
        .await;
        std::io::Error::other("not this package's")
    }

    /// `remove_dir_all`, but only for a folder of package `p`; anything else is refused and logged.
    async fn remove_package_dir(&self, dir: &Path, p: &PackageView) -> std::io::Result<()> {
        if !self.may_remove(dir, p) {
            return Err(self.refused(p, dir).await);
        }
        match tokio::fs::remove_dir_all(dir).await {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }

    /// Like `remove_package_dir`, but the slow part runs in the background: the folder is
    /// renamed out of the way first, so the package can start over in its place. For the
    /// scheduler loop, which a big delete would hold up.
    async fn discard_package_dir(&self, dir: &Path, p: &PackageView) {
        if !self.may_remove(dir, p) {
            self.refused(p, dir).await;
            return;
        }
        let trash = dir.with_file_name(format!("{DISCARD_PREFIX}{}", crate::new_id()));
        match guard::rename_new(dir, &trash).await {
            Ok(()) => {
                let (db, id, dir) = (self.db.clone(), p.id.clone(), dir.to_path_buf());
                tokio::spawn(async move {
                    if let Err(e) = tokio::fs::remove_dir_all(&trash).await {
                        let msg = format!("deleting {} failed: {e}", dir.display());
                        write_log(&db, Some(&id), LogLevel::Warn, &msg).await;
                    }
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                let msg = format!("deleting {} failed: {e}", dir.display());
                self.log(Some(&p.id), LogLevel::Warn, &msg).await;
            }
        }
    }

    async fn log(&self, package_id: Option<&str>, level: LogLevel, message: &str) {
        write_log(&self.db, package_id, level, message).await;
    }
}

/// Writes to the log the UI shows and to the server's own output, so `docker logs` has
/// everything the UI has.
pub(crate) async fn write_log(
    db: &SqlitePool,
    package_id: Option<&str>,
    level: LogLevel,
    message: &str,
) {
    let name = match crate::db::log::add(db, package_id, level, message).await {
        Ok(name) => name,
        Err(err) => {
            tracing::warn!("writing log: {err}");
            None
        }
    };
    let line = match (&name, package_id) {
        (Some(name), _) => format!("[{name}] {message}"),
        (None, Some(id)) => format!("[{id}] {message}"),
        (None, None) => message.to_string(),
    };
    match level {
        LogLevel::Error => tracing::error!(target: "holsdir", "{line}"),
        LogLevel::Warn => tracing::warn!(target: "holsdir", "{line}"),
        LogLevel::Info => tracing::info!(target: "holsdir", "{line}"),
        LogLevel::Hook => tracing::info!(target: "holsdir", "hook: {line}"),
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
        let settings = crate::db::settings::load(&db).await?;
        let download_dir = download_dir(&settings, &cfg.download_dir);
        let started = format!(
            "holsdir {} started; downloading to {}",
            crate::VERSION,
            download_dir.display()
        );
        write_log(&db, None, LogLevel::Info, &started).await;
        if cfg.sevenzip.is_none() {
            let msg = "7-Zip (7zz or 7z) not found in PATH: archives won't be extracted";
            write_log(&db, None, LogLevel::Warn, msg).await;
        }
        if cfg.mediainfo.is_none() {
            let msg = "mediainfo not found in PATH: quality tags come from release names only";
            write_log(&db, None, LogLevel::Warn, msg).await;
        }
        // Not fatal: the folder can be fixed in the settings once the UI is up.
        if let Err(e) = tokio::fs::create_dir_all(&download_dir).await {
            let msg = format!("download folder {}: {e}", download_dir.display());
            write_log(&db, None, LogLevel::Error, &msg).await;
        }
        tokio::spawn(sweep_discarded(vec![download_dir.clone()]));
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
            dir_names: tokio::sync::Mutex::default(),
            emitting: tokio::sync::Mutex::default(),
            cmd: tx,
            woken: AtomicBool::new(false),
            hoster_buckets: Mutex::default(),
            router: router::RouterState::default(),
            sevenzip: cfg.sevenzip,
            extract_always_allowed: cfg.extract_always_allowed,
            extract: extract::ExtractState::default(),
            mediainfo: cfg.mediainfo,
            tvmaze_url: cfg.tvmaze_url,
            tmdb_url: cfg.tmdb_url,
            organize: organize::OrganizeState::default(),
            checking: Mutex::default(),
            verify_turns: Mutex::default(),
            intakes: Mutex::default(),
            speed: AtomicU64::new(0),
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
        self.check_library_apart(&settings)?;
        let old = self.inner.settings();
        if settings.download_dir != old.download_dir {
            self.check_download_dir(&settings).await?;
        }
        // Also checked when the feature is switched on: the folder may have broken since.
        if let Some(d) = &settings.extract_dir
            && settings.extract
            && (settings.extract_dir != old.extract_dir || !old.extract)
        {
            check_writable("extraction folder", Path::new(d)).await?;
        }
        for ((name, dir, _), (_, old_dir, _)) in
            settings.libraries().into_iter().zip(old.libraries())
        {
            if let Some(d) = dir
                && settings.organize
                && (dir != old_dir || !old.organize)
            {
                check_writable(&format!("{name} folder"), Path::new(d)).await?;
            }
        }
        crate::db::settings::save(&self.inner.db, &settings).await?;
        *self.inner.settings.write().unwrap() = settings.clone();
        if settings.paused != old.paused {
            let msg = if settings.paused {
                "all downloads paused"
            } else {
                "all downloads resumed"
            };
            self.inner.log(None, LogLevel::Info, msg).await;
        }
        let changes = settings_changes(&old, &settings);
        if !changes.is_empty() {
            let msg = format!("settings changed: {}", changes.join("; "));
            self.inner.log(None, LogLevel::Info, &msg).await;
        }
        self.inner
            .cmd
            .send(Cmd::SettingsChanged)
            .map_err(|_| EngineError::Stopped)?;
        Ok(settings)
    }

    /// Downloads and extractions get deleted; the media libraries never are. So neither may be
    /// a library, inside one, or around one.
    fn check_library_apart(&self, s: &Settings) -> Result<(), EngineError> {
        let download = download_dir(s, &self.inner.default_download_dir);
        let dirs = [
            Some(("download folder", download.as_path())),
            s.extract_dir
                .as_deref()
                .map(|d| ("extraction folder", Path::new(d))),
        ];
        for (name, media, _) in s.libraries() {
            let Some(media) = media.map(Path::new) else {
                continue;
            };
            for (what, dir) in dirs.iter().flatten() {
                if dir.starts_with(media) || media.starts_with(dir) {
                    return Err(EngineError::Invalid(format!(
                        "the {what} and the {name} folder must be separate folders (one may not contain the other)"
                    )));
                }
            }
        }
        Ok(())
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
        check_writable("download folder", &dir).await?;
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| EngineError::Invalid(format!("download folder {}: {e}", dir.display())))
    }

    /// Bytes/s across all downloads right now.
    pub fn speed(&self) -> u64 {
        self.inner.speed.load(Ordering::Relaxed)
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
            archive_progress: self.inner.extract.progress.lock().unwrap().clone(),
        })
    }

    /// Moves a staged package into the download list; with `start` false its files wait paused.
    pub async fn confirm_package(&self, id: &str, start: bool) -> Result<(), EngineError> {
        if !db::confirm_package(&self.inner.db, id, start).await? {
            self.package(id).await?;
            return Err(EngineError::Invalid("package is not staged".into()));
        }
        self.inner.emit_package(id).await;
        let msg = if start {
            "confirmed: queued for download"
        } else {
            "confirmed: added paused"
        };
        self.inner.log(Some(id), LogLevel::Info, msg).await;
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
        if p.name == name {
            return Ok(());
        }
        db::rename_package(&self.inner.db, id, name).await?;
        crate::db::log::rename_package(&self.inner.db, id, name).await?;
        let mut msg = format!("renamed \"{}\" → \"{name}\"", p.name);
        // Nothing on disk yet: the download folder follows the new name.
        let base = http::sanitize(name);
        if p.staged && base != p.dir_name {
            let _dir_names = self.inner.dir_names.lock().await;
            let dir_name = self.unique_dir_name(&base).await?;
            if db::set_dir_name(&self.inner.db, id, &dir_name).await? {
                msg.push_str(&format!("; folder name {dir_name}"));
            }
        }
        self.inner.log(Some(id), LogLevel::Info, &msg).await;
        self.inner.emit_package(id).await;
        Ok(())
    }

    /// Sets the package's archive password. It joins the saved list once it opened an archive.
    pub async fn set_password(&self, id: &str, password: Option<&str>) -> Result<(), EngineError> {
        let password = password.map(str::trim).filter(|p| !p.is_empty());
        if !db::set_package_password(&self.inner.db, id, password).await? {
            return Err(EngineError::NotFound);
        }
        // Never the password itself: logs get shared, e.g. in bug reports.
        let msg = match password {
            Some(_) => "archive password set",
            None => "archive password cleared",
        };
        self.inner.log(Some(id), LogLevel::Info, msg).await;
        self.inner.emit_package(id).await;
        Ok(())
    }

    /// Stops the package's downloads; they keep their progress.
    pub async fn pause_package(&self, id: &str) -> Result<(), EngineError> {
        self.package(id).await?;
        self.request(|reply| Cmd::Pause(id.to_string(), reply))
            .await?;
        self.inner.log(Some(id), LogLevel::Info, "paused").await;
        Ok(())
    }

    /// Queues paused and failed files again (failed ones start with a fresh retry budget).
    pub async fn resume_package(&self, id: &str) -> Result<(), EngineError> {
        self.request(|reply| Cmd::Resume(id.to_string(), reply))
            .await?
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
        if p.organize_status == Some(OrganizeStatus::Running) {
            return Err(EngineError::Invalid("package is being organized".into()));
        }
        let password = password.map(str::trim).filter(|p| !p.is_empty());
        if let Some(pw) = password {
            db::set_package_password(&self.inner.db, id, Some(pw)).await?;
        }
        let retried = crate::db::archives::retry_package(&self.inner.db, id).await?;
        let new = extract::register(&self.inner, &p, true).await;
        if retried == 0 && new == 0 {
            return Err(EngineError::Invalid(
                "nothing to extract: no archives, a part is missing, or extracted already".into(),
            ));
        }
        let with = if password.is_some() {
            " with a new password"
        } else {
            ""
        };
        let msg = format!(
            "extraction requested{with}: {} archive(s)",
            retried + new as u64
        );
        self.inner.log(Some(id), LogLevel::Info, &msg).await;
        // An organize run before extracting found no videos; it runs again once extracted.
        db::clear_empty_organize(&self.inner.db, id).await?;
        self.inner.emit_package(id).await;
        self.inner.extract.notify.notify_one();
        Ok(())
    }

    /// Finishes a package despite missing files or failed extractions, with what is there.
    pub async fn finish_package(&self, id: &str) -> Result<(), EngineError> {
        let p = self.package(id).await?;
        if p.finished_at.is_some() {
            return Err(EngineError::Invalid("package is finished already".into()));
        }
        if !p.files.iter().any(|f| f.status == FileStatus::Done) {
            return Err(EngineError::Invalid(
                "nothing was downloaded; remove the package instead".into(),
            ));
        }
        let finished = self.request(|reply| Cmd::Finish(id.to_string(), reply));
        if !finished.await? {
            return Err(EngineError::Invalid(
                "still downloading or extracting".into(),
            ));
        }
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
        filter: &crate::db::log::Filter,
    ) -> Result<Vec<crate::model::LogEntry>, EngineError> {
        Ok(crate::db::log::list(&self.inner.db, filter).await?)
    }

    /// Adds an entry to the log (and the server output), e.g. for API actions.
    pub async fn write_log(&self, package_id: Option<&str>, level: LogLevel, message: &str) {
        self.inner.log(package_id, level, message).await;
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
        self.inner
            .log(Some(id), LogLevel::Info, "organize requested")
            .await;
        self.inner.emit_package(id).await;
        self.inner.organize.notify.notify_one();
        Ok(())
    }

    /// Per-package override of the `extract` setting; None follows the setting.
    pub async fn set_extract(&self, id: &str, extract: Option<bool>) -> Result<(), EngineError> {
        if !db::set_package_extract(&self.inner.db, id, extract).await? {
            return Err(EngineError::NotFound);
        }
        let msg = format!("extract: {}", override_label(extract));
        self.inner.log(Some(id), LogLevel::Info, &msg).await;
        self.inner.emit_package(id).await;
        Ok(())
    }

    /// Per-package override of the `organize` setting; None follows the setting.
    pub async fn set_organize(&self, id: &str, organize: Option<bool>) -> Result<(), EngineError> {
        if !db::set_package_organize(&self.inner.db, id, organize).await? {
            return Err(EngineError::NotFound);
        }
        let msg = format!("organize: {}", override_label(organize));
        self.inner.log(Some(id), LogLevel::Info, &msg).await;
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

    /// Versions of 7-Zip and MediaInfo, as far as they are found and report one.
    pub fn tool_versions(&self) -> (Option<String>, Option<String>) {
        let i = &self.inner;
        (
            i.sevenzip.as_ref().and_then(|t| t.version.clone()),
            i.mediainfo.as_ref().and_then(|t| t.version.clone()),
        )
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

/// Creates `dir` if needed and writes a probe file: an existing read-only folder passes
/// `create_dir_all`, so only a real write shows the folder can be used.
async fn check_writable(what: &str, dir: &Path) -> Result<(), EngineError> {
    let probe = dir.join(".holsdir-write-test");
    let res = async {
        tokio::fs::create_dir_all(dir).await?;
        tokio::fs::write(&probe, b"").await?;
        tokio::fs::remove_file(&probe).await
    }
    .await;
    res.map_err(|e| EngineError::Invalid(format!("{what} {} is not writable: {e}", dir.display())))
}

fn override_label(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "on",
        Some(false) => "off",
        None => "as in settings",
    }
}

/// Settings whose values may not appear in the log: logs get shared, e.g. in bug reports.
const SECRET_SETTINGS: &[&str] = &["tmdb_api_key", "hooks"];

/// `name: old → new` per changed setting; secret ones by name only. `paused` is logged apart.
fn settings_changes(old: &Settings, new: &Settings) -> Vec<String> {
    let (Ok(serde_json::Value::Object(old)), Ok(serde_json::Value::Object(new))) =
        (serde_json::to_value(old), serde_json::to_value(new))
    else {
        return Vec::new();
    };
    let short = |v: Option<&serde_json::Value>| {
        let s = v.map_or_else(|| "null".into(), |v| v.to_string());
        match s.char_indices().nth(80) {
            Some((i, _)) => format!("{}…", &s[..i]),
            None => s,
        }
    };
    new.iter()
        .filter(|(k, v)| *k != "paused" && old.get(*k) != Some(*v))
        .map(|(k, v)| match SECRET_SETTINGS.contains(&k.as_str()) {
            true => k.clone(),
            false => format!("{k}: {} → {}", short(old.get(k)), short(Some(v))),
        })
        .collect()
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
