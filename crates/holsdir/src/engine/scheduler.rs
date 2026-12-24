//! The scheduler loop. It owns the set of running transfers; everything that starts or
//! stops a transfer goes through it, so there are no races between commands.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::db::packages as db;
use crate::events::{Event, FileProgress, Progress};
use crate::model::{FileStatus, FileView, LogLevel};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::engine::error::DlError;
use crate::engine::transfer::{self, Job, Transfer};
use crate::engine::{
    Cmd, EngineError, Inner, extract, guard, hooks, http, human, links, organize, package, router,
    verify,
};

/// Running transfers persist their chunk map this often.
const PERSIST_EVERY: Duration = Duration::from_secs(3);
/// Longest sleep, in seconds, before looking at the clock again: retry times are wall clock, and
/// a sleep doesn't notice the machine being suspended or its clock being set.
const MAX_SLEEP: u64 = 60;
/// Fresh downloads of a file that arrives broken; after that the upload itself is bad.
const CORRUPT_RETRIES: i64 = 2;

/// A finished download. `turn` is dropped once it's stored as done.
#[derive(Clone)]
struct Completed {
    name: String,
    size: u64,
    turn: verify::Turn,
}

struct Running {
    /// Tells this transfer's result from that of an earlier one of the same file.
    run: u64,
    /// Set when the download completed, before `Done` is sent: a command that stops the
    /// transfer in between finds it here instead of throwing a finished file away.
    completed: Arc<std::sync::Mutex<Option<Completed>>>,
    package_id: String,
    hoster: String,
    cancel: CancellationToken,
    handle: JoinHandle<()>,
    transfer: Arc<Transfer>,
    last_session: u64,
    speed: f64,
    started: Instant,
}

struct Done {
    file_id: String,
    run: u64,
    result: Result<Completed, DlError>,
}

pub(crate) struct Scheduler {
    e: Arc<Inner>,
    /// Packages that already had a file start (for the `download_started` hook).
    started: HashSet<String>,
    /// Whether anything ran since the queue was last empty (for the `queue_empty` hook).
    busy: bool,
    running: HashMap<String, Running>,
    runs: u64,
    /// Times a file arrived broken. Apart from `retries`, which network trouble uses up too.
    corrupt: HashMap<String, i64>,
    done_tx: mpsc::UnboundedSender<Done>,
    done_rx: mpsc::UnboundedReceiver<Done>,
    last_tick: Instant,
    last_persist: Instant,
}

impl Scheduler {
    pub(crate) fn new(e: Arc<Inner>) -> Self {
        let (done_tx, done_rx) = mpsc::unbounded_channel();
        Self {
            e,
            running: HashMap::new(),
            runs: 0,
            corrupt: HashMap::new(),
            started: HashSet::new(),
            busy: false,
            done_tx,
            done_rx,
            last_tick: Instant::now(),
            last_persist: Instant::now(),
        }
    }

    pub(crate) async fn run(mut self, mut cmds: mpsc::UnboundedReceiver<Cmd>) {
        package::recover(&self.e).await;
        let mut tick = self.ticker();
        loop {
            let retry_in = self.next_retry().await;
            let fill;
            tokio::select! {
                cmd = cmds.recv() => match cmd {
                    Some(Cmd::Wake) => {
                        // Before `fill` reads the queue: a change after that wakes us again.
                        self.e.woken.store(false, Ordering::SeqCst);
                        fill = true;
                    }
                    Some(Cmd::SettingsChanged) => {
                        self.settings_changed().await;
                        tick = self.ticker();
                        fill = true;
                    }
                    Some(Cmd::Pause(id, reply)) => {
                        self.pause(&id).await;
                        let _ = reply.send(());
                        fill = true;
                    }
                    Some(Cmd::Remove { id, delete_files, reply }) => {
                        let _ = reply.send(self.remove(&id, delete_files).await);
                        fill = true;
                    }
                    Some(Cmd::Redownload { id, start, reply }) => {
                        let _ = reply.send(self.redownload(&id, start).await);
                        fill = true;
                    }
                    Some(Cmd::Link { id, action, reply }) => {
                        let _ = reply.send(self.link(&id, action).await);
                        fill = true;
                    }
                    Some(Cmd::Resume(id, reply)) => {
                        let _ = reply.send(self.resume(&id).await);
                        fill = true;
                    }
                    Some(Cmd::Finish(id, reply)) => {
                        let _ = reply.send(package::finish(&self.e, &id, true).await);
                        fill = false;
                    }
                    Some(Cmd::Settled(id)) => {
                        package::downloads_settled(&self.e, &id).await;
                        fill = false;
                    }
                    Some(Cmd::Extracted(id)) => {
                        package::extracted(&self.e, &id).await;
                        fill = false;
                    }
                    Some(Cmd::Shutdown(reply)) => {
                        self.stop_all(FileStatus::Queued).await;
                        let _ = reply.send(());
                        return;
                    }
                    None => {
                        self.stop_all(FileStatus::Queued).await;
                        return;
                    }
                },
                Some(done) = self.done_rx.recv() => {
                    self.finished(done).await;
                    fill = true;
                }
                // Idle there is nothing to report, once the speed went back to 0.
                _ = tick.tick(), if !self.running.is_empty()
                    || self.e.speed.load(Ordering::Relaxed) > 0 =>
                {
                    self.tick().await;
                    // A tick restarts the sleep below, which would never end: at its minimum
                    // a retry is due now.
                    fill = retry_in <= Duration::from_secs(1);
                }
                _ = tokio::time::sleep(retry_in) => fill = true,
            }
            if fill && let Err(e) = self.fill().await {
                self.e
                    .log(None, LogLevel::Error, &format!("scheduler: {e}"))
                    .await;
            }
        }
    }

    fn ticker(&self) -> tokio::time::Interval {
        let ms = self.e.settings().progress_interval_ms.max(100);
        let period = Duration::from_millis(ms);
        let mut t = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        t
    }

    async fn next_retry(&self) -> Duration {
        let file = db::next_retry_at(&self.e.db).await.ok().flatten();
        let hoster = self.e.router.next_unblock();
        let wait = match file.into_iter().chain(hoster).min() {
            Some(at) => (at - crate::db::now()).max(0) as u64 + 1,
            None => MAX_SLEEP,
        };
        Duration::from_secs(wait.min(MAX_SLEEP))
    }

    /// Starts queued files while the global and per-hoster limits allow.
    async fn fill(&mut self) -> sqlx::Result<()> {
        let s = self.e.settings();
        if s.paused {
            return Ok(());
        }
        let mut free = (s.max_parallel_downloads as usize).saturating_sub(self.running.len());
        if free == 0 {
            return Ok(());
        }
        let runnable = db::runnable_files(&self.e.db).await?;
        if runnable.is_empty() && self.running.is_empty() && self.busy {
            let waiting = db::next_retry_at(&self.e.db).await?.is_some();
            if !waiting {
                self.busy = false;
                self.e
                    .log(None, LogLevel::Info, "download queue is empty")
                    .await;
                hooks::fire(&self.e, "queue_empty", None, &[]);
            }
        }
        if runnable.is_empty() {
            return Ok(());
        }
        let mut per_hoster: HashMap<String, u32> = HashMap::new();
        for r in self.running.values() {
            *per_hoster.entry(r.hoster.clone()).or_default() += 1;
        }
        let accounts = crate::db::accounts::list(&self.e.db).await?;
        for file in runnable {
            if free == 0 {
                break;
            }
            if self.running.contains_key(&file.id)
                || self.e.checking.lock().unwrap().contains(&file.id)
            {
                continue;
            }
            // The hoster's free limit holds for all its links: they wait it out without asking
            // the hoster each, and show why (a plain "queued" looks stuck, e.g. after a resume).
            if !router::has_account_route(&accounts, &file.hoster)
                && let Some((until, reason)) = self.e.router.free_block(&file.hoster)
            {
                if db::park_queued(&self.e.db, &file.id, until, &reason).await? {
                    self.e.emit_file(&file.id).await;
                }
                continue;
            }
            // Per-hoster cap: the user's setting and the plugin's limit, whichever is tighter.
            let plugin_max = router::hoster_limits(&self.e, &accounts, &file.hoster).max_parallel;
            let user_max = s.hoster(&file.hoster).max_parallel;
            let max = [user_max.unwrap_or(0), plugin_max]
                .into_iter()
                .filter(|&m| m > 0)
                .min();
            let count = per_hoster.entry(file.hoster.clone()).or_default();
            if max.is_some_and(|max| *count >= max) {
                continue;
            }
            if self.start(file, s.max_conns_per_file).await? {
                *count += 1;
                free -= 1;
            }
        }
        Ok(())
    }

    /// Starts the file unless it stopped being runnable since `fill` listed it.
    async fn start(&mut self, file: FileView, max_conns: u32) -> sqlx::Result<bool> {
        let Some(dir_name) = db::package_dir_name(&self.e.db, &file.package_id).await? else {
            return Ok(false);
        };
        if !db::claim_file(&self.e.db, &file.id).await? {
            return Ok(false);
        }
        // `fill` may have listed the file before its link check stored the size and name.
        let file = db::get_file(&self.e.db, &file.id).await?.unwrap_or(file);
        self.e.emit_file(&file.id).await;
        self.busy = true;
        if self.started.insert(file.package_id.clone())
            && let Some(p) = db::get_package(&self.e.db, &file.package_id).await?
        {
            let dir = self.e.download_dir().join(&dir_name);
            let msg = format!("downloading into {}", dir.display());
            self.e.log(Some(&p.id), LogLevel::Info, &msg).await;
            hooks::fire(&self.e, "download_started", Some(&p), &[]);
        }

        self.runs += 1;
        let run = self.runs;
        let cancel = CancellationToken::new();
        let transfer = Arc::new(Transfer::new(file.bytes_done.max(0) as u64));
        let completed = Arc::new(std::sync::Mutex::new(None));
        let done_slot = completed.clone();
        let buckets = vec![
            self.e.global_bucket.clone(),
            self.e.hoster_bucket(&file.hoster),
        ];
        let (e, done_tx, t, c) = (
            self.e.clone(),
            self.done_tx.clone(),
            transfer.clone(),
            cancel.clone(),
        );
        let (file_id, package_id, hoster) = (
            file.id.clone(),
            file.package_id.clone(),
            file.hoster.clone(),
        );
        let handle = tokio::spawn(async move {
            let result = download(&e, &file, &dir_name, t.clone(), c, buckets, max_conns).await;
            if let Ok(ok) = &result {
                *done_slot.lock().unwrap() = Some(ok.clone());
            }
            // A corrupt file is gone: nothing to resume from.
            if result
                .as_ref()
                .is_err_and(|e| !matches!(e, DlError::Corrupt(_)))
            {
                save(&e, &file.id, &t).await;
            }
            let _ = done_tx.send(Done {
                file_id: file.id,
                run,
                result,
            });
        });
        self.running.insert(
            file_id,
            Running {
                run,
                completed,
                package_id,
                hoster,
                cancel,
                handle,
                transfer,
                last_session: 0,
                speed: 0.0,
                started: Instant::now(),
            },
        );
        Ok(true)
    }

    async fn finished(&mut self, done: Done) {
        // A transfer a command stopped: the command already set the file's state, and the file
        // may be running again by now (redownload) under a new run, which this must not touch.
        if self
            .running
            .get(&done.file_id)
            .is_none_or(|r| r.run != done.run)
        {
            return;
        }
        let Some(running) = self.running.remove(&done.file_id) else {
            return;
        };
        let db = &self.e.db;
        let Ok(Some(file)) = db::get_file(db, &done.file_id).await else {
            return;
        };
        // An attempt that moved bytes earns a fresh retry budget: a long download may drop
        // many times and still get there.
        let retries = if running.transfer.session_bytes() > 0 {
            1
        } else {
            file.retries + 1
        };
        // Some((name, ok)) when the file reached a final state.
        let mut settled: Option<(String, bool)> = None;
        let res = match done.result {
            Ok(done) => {
                self.corrupt.remove(&file.id);
                let took = (running.started.elapsed(), running.transfer.session_bytes());
                return self.complete(&file.id, done, Some(took)).await;
            }
            // Only a stop cancels, and a stop removes the transfer first. Should one get here
            // anyway, the file goes back to the queue instead of hanging as "downloading".
            Err(DlError::Cancelled) => db::set_status(db, &file.id, FileStatus::Queued).await,
            Err(DlError::Offline(s)) => {
                settled = Some((file.name.clone(), false));
                let msg = format!("{}: offline (HTTP {s})", file.name);
                self.e
                    .log(Some(&file.package_id), LogLevel::Warn, &msg)
                    .await;
                db::set_failed(
                    db,
                    &file.id,
                    FileStatus::Offline,
                    &format!("offline (HTTP {s})"),
                )
                .await
            }
            Err(DlError::Fatal(msg)) => {
                settled = Some((file.name.clone(), false));
                self.give_up(&file, &msg).await
            }
            Err(DlError::NoAccount(msg)) => {
                let res = db::set_failed(db, &file.id, FileStatus::Failed, &msg).await;
                // One may work again since this attempt looked. Its check restarts failed files,
                // but this one wasn't failed yet; read after storing that, so one of us sees it.
                let accounts = crate::db::accounts::list(db).await.unwrap_or_default();
                if router::has_account_route(&accounts, &file.hoster) {
                    db::requeue_file(db, &file.id).await.map(drop)
                } else {
                    settled = Some((file.name.clone(), false));
                    let log = format!("{}: {msg}", file.name);
                    self.e
                        .log(Some(&file.package_id), LogLevel::Error, &log)
                        .await;
                    res
                }
            }
            Err(DlError::Wait { secs, reason }) => {
                let wait = human::duration(Duration::from_secs(secs));
                let msg = format!("{}: waiting {wait}: {reason}", file.name);
                self.e
                    .log(Some(&file.package_id), LogLevel::Info, &msg)
                    .await;
                let at = crate::db::now() + secs as i64;
                db::set_waiting(db, &file.id, file.retries, at, &reason).await
            }
            // No retry limit: an outage must not fail downloads for good.
            Err(DlError::Network(msg)) => {
                let wait = backoff_secs(retries);
                let log = format!(
                    "{}: network trouble, retrying in {}: {msg}",
                    file.name,
                    human::duration(Duration::from_secs(wait as u64))
                );
                self.e
                    .log(Some(&file.package_id), LogLevel::Warn, &log)
                    .await;
                let at = crate::db::now() + wait;
                db::set_waiting(db, &file.id, retries, at, &format!("network: {msg}")).await
            }
            // Not `retries`: without range support an attempt moves bytes every time, and would
            // download until the disk is full again every few seconds.
            Err(DlError::Disk(msg)) => {
                let retries = file.retries + 1;
                let wait = backoff_secs(retries);
                let dir = self.e.download_dir();
                let msg = format!("can't write to {}: {msg}", dir.display());
                let log = format!(
                    "{}: {msg}; trying again in {}",
                    file.name,
                    human::duration(Duration::from_secs(wait as u64))
                );
                self.e
                    .log(Some(&file.package_id), LogLevel::Error, &log)
                    .await;
                db::set_waiting(db, &file.id, retries, crate::db::now() + wait, &msg).await
            }
            Err(DlError::Temporary(msg)) => {
                let max = self.e.settings().max_retries as i64;
                self.retry(&file, retries, max, &msg, &mut settled).await
            }
            // Its file is gone, so is its progress.
            Err(DlError::Corrupt(msg)) => match db::clear_progress(db, &file.id).await {
                Ok(()) => {
                    let times = self.corrupt.entry(file.id.clone()).or_default();
                    *times += 1;
                    let times = *times;
                    let max = CORRUPT_RETRIES.min(self.e.settings().max_retries as i64);
                    if times > max {
                        self.corrupt.remove(&file.id);
                    }
                    self.retry(&file, times, max, &msg, &mut settled).await
                }
                Err(e) => Err(e),
            },
        };
        if let Err(e) = res {
            tracing::error!(file = file.id, "saving result: {e}");
        }
        self.e.emit_file(&file.id).await;
        if let Some((name, ok)) = settled {
            package::file_settled(&self.e, &file.package_id, &name, ok).await;
        }
    }

    /// The file is downloaded. `took`: how long this attempt ran and the bytes it moved.
    async fn complete(&self, id: &str, done: Completed, took: Option<(Duration, u64)>) {
        let Completed { name, size, turn } = done;
        let Ok(Some(file)) = db::get_file(&self.e.db, id).await else {
            return;
        };
        if let Err(e) = db::set_done(&self.e.db, id, &name, size as i64).await {
            tracing::error!(file = id, "saving result: {e}");
        }
        drop(turn);
        let detail = match took {
            Some((d, moved)) if moved == size => human::transfer(size, Some(d)),
            Some((d, moved)) => format!(
                "{}, resumed: {}",
                human::bytes(size),
                human::transfer(moved, Some(d))
            ),
            None => human::bytes(size),
        };
        let via = match file.route.as_deref() {
            Some("free") | None => "free download".to_string(),
            Some(service) => format!("{service} account"),
        };
        let msg = format!("downloaded {name}: {detail}, via {via}");
        self.e
            .log(Some(&file.package_id), LogLevel::Info, &msg)
            .await;
        self.e.emit_file(id).await;
        package::file_settled(&self.e, &file.package_id, &name, true).await;
    }

    /// Records the downloads a stop caught already finished, instead of throwing them away.
    async fn keep(&self, completed: Vec<(String, Completed)>) {
        for (id, done) in completed {
            self.complete(&id, done, None).await;
        }
    }

    /// Waits and tries again, or gives up after `max` retries.
    async fn retry(
        &self,
        file: &FileView,
        retries: i64,
        max: i64,
        msg: &str,
        settled: &mut Option<(String, bool)>,
    ) -> sqlx::Result<()> {
        if retries > max {
            *settled = Some((file.name.clone(), false));
            return self
                .give_up(file, &format!("gave up after {max} retries: {msg}"))
                .await;
        }
        let wait = backoff_secs(retries);
        let log = format!(
            "{}: retry {retries}/{max} in {}: {msg}",
            file.name,
            human::duration(Duration::from_secs(wait as u64))
        );
        self.e
            .log(Some(&file.package_id), LogLevel::Warn, &log)
            .await;
        let at = crate::db::now() + wait;
        db::set_waiting(&self.e.db, &file.id, retries, at, msg).await
    }

    /// Marks the file failed for good and logs why.
    async fn give_up(&self, file: &FileView, msg: &str) -> sqlx::Result<()> {
        self.e
            .log(
                Some(&file.package_id),
                LogLevel::Error,
                &format!("{}: {msg}", file.name),
            )
            .await;
        db::set_failed(&self.e.db, &file.id, FileStatus::Failed, msg).await
    }

    async fn tick(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64().max(0.001);
        self.last_tick = now;
        let mut files = Vec::with_capacity(self.running.len());
        let mut total = 0.0;
        for (id, r) in self.running.iter_mut() {
            let session = r.transfer.session_bytes();
            let instant = (session - r.last_session) as f64 / dt;
            r.last_session = session;
            let verifying = r.transfer.verifying();
            // Light smoothing so the numbers don't jitter with every network burst. Not while
            // verifying: nothing is downloading, and the old speed would take seconds to fade.
            r.speed = if verifying {
                0.0
            } else if r.speed == 0.0 {
                instant
            } else {
                0.25 * r.speed + 0.75 * instant
            };
            total += r.speed;
            files.push(FileProgress {
                id: id.clone(),
                bytes_done: r.transfer.bytes_done() as i64,
                speed: r.speed as u64,
                connections: r.transfer.connections(),
                verifying,
                countdown: r.transfer.countdown(),
            });
        }
        self.e.speed.store(total as u64, Ordering::Relaxed);
        if files.is_empty() {
            return;
        }
        self.e.bus.send(Event::Progress(Progress {
            total_speed: total as u64,
            files,
        }));
        if now.duration_since(self.last_persist) >= PERSIST_EVERY {
            self.last_persist = now;
            for (id, r) in &self.running {
                save(&self.e, id, &r.transfer).await;
            }
        }
    }

    async fn settings_changed(&mut self) {
        self.e.apply_rates();
        let paused = self.e.settings().paused;
        if paused {
            self.stop_all(FileStatus::Queued).await;
        }
        self.e.bus.send(Event::QueuePaused { paused });
    }

    async fn pause(&mut self, package_id: &str) {
        let from = [
            FileStatus::Queued,
            FileStatus::Waiting,
            FileStatus::Downloading,
        ];
        let ids = db::transition_package_files(&self.e.db, package_id, &from, FileStatus::Paused)
            .await
            .unwrap_or_default();
        let completed = self.stop(|_, r| r.package_id == package_id).await;
        for id in ids {
            self.e.emit_file(&id).await;
        }
        self.keep(completed).await;
    }

    async fn resume(&mut self, id: &str) -> Result<(), EngineError> {
        let p = db::get_package(&self.e.db, id)
            .await?
            .ok_or(EngineError::NotFound)?;
        // Finished without some files: those stay behind.
        if p.finished_at.is_some() {
            return Err(EngineError::Invalid("package is finished already".into()));
        }
        let from = [FileStatus::Paused, FileStatus::Failed];
        let files = db::transition_package_files(&self.e.db, id, &from, FileStatus::Queued).await?;
        if !files.is_empty() {
            let msg = format!("resumed: {} link(s) queued", files.len());
            self.e.log(Some(id), LogLevel::Info, &msg).await;
        }
        for file in files {
            self.e.emit_file(&file).await;
        }
        Ok(())
    }

    async fn remove(&mut self, id: &str, delete_files: bool) -> bool {
        let Ok(Some(p)) = db::get_package(&self.e.db, id).await else {
            return false;
        };
        self.stop(|_, r| r.package_id == id).await;
        // An unfinished package's partial files are useless without it, so they always go.
        let dirs = if p.finished_at.is_none() || delete_files {
            self.e.package_roots(&p).await
        } else {
            Vec::new()
        };
        let msg = match (p.finished_at, dirs.is_empty()) {
            (_, false) => format!("removed; deleting {}", list_dirs(&dirs)),
            (Some(_), true) if !p.folder_removed && p.download_path.is_some() => format!(
                "removed from the list; files stay in {}",
                p.download_path.as_deref().unwrap_or_default()
            ),
            _ => "removed from the list".to_string(),
        };
        // Before the rows go, so the entry still finds the package's name.
        self.e.log(Some(id), LogLevel::Info, &msg).await;
        // Rows first, so the extraction worker can't take up another of its sets; then running
        // extractions stop, before the folder goes.
        if let Err(e) = db::delete_package(&self.e.db, id).await {
            self.e
                .log(Some(id), LogLevel::Error, &format!("removing failed: {e}"))
                .await;
            return false;
        }
        extract::cancel_package(&self.e, id).await;
        // Only removed from the list: its videos still go to the library.
        if !dirs.is_empty() {
            organize::cancel_package(&self.e, id).await;
        }
        self.discard(&p, &dirs).await;
        self.e
            .emit_removed(Event::PackageRemoved { id: id.to_string() })
            .await;
        true
    }

    async fn redownload(&mut self, id: &str, start: bool) -> bool {
        let Ok(Some(p)) = db::get_package(&self.e.db, id).await else {
            return false;
        };
        self.stop(|_, r| r.package_id == id).await;
        // Same order as `remove`: its sets are gone from the database before extractions stop
        // and the folder goes. Nothing starts before this returns: the loop fills afterwards.
        let status = if start {
            FileStatus::Queued
        } else {
            FileStatus::Paused
        };
        match db::reset_package(&self.e.db, id, status).await {
            Ok(true) => {}
            Ok(false) => return false,
            Err(e) => {
                let msg = format!("redownload failed: {e}");
                self.e.log(Some(id), LogLevel::Error, &msg).await;
                return false;
            }
        }
        extract::cancel_package(&self.e, id).await;
        organize::cancel_package(&self.e, id).await;
        let dirs = self.e.package_roots(&p).await;
        self.discard(&p, &dirs).await;
        // Starting over: `download_started` fires again.
        self.started.remove(id);
        for f in &p.files {
            self.corrupt.remove(&f.id);
        }
        let mut msg = "redownloading from scratch".to_string();
        if !dirs.is_empty() {
            msg.push_str(&format!("; deleting {}", list_dirs(&dirs)));
        }
        if !start {
            msg.push_str("; paused");
        }
        self.e.log(Some(id), LogLevel::Info, &msg).await;
        self.e.emit_package(id).await;
        true
    }

    /// The package's folders go in the background: a big delete would hold up this loop.
    async fn discard(&self, p: &crate::model::PackageView, dirs: &[PathBuf]) {
        for dir in dirs {
            self.e.discard_package_dir(dir, p).await;
        }
    }

    async fn link(&mut self, id: &str, action: links::LinkAction) -> Result<(), EngineError> {
        let file = db::get_file(&self.e.db, id)
            .await?
            .ok_or(EngineError::NotFound)?;
        // Before anything of it is stopped or deleted.
        links::allowed(&self.e, &file, &action).await?;
        if matches!(action, links::LinkAction::Replace { .. })
            && !matches!(
                file.status,
                FileStatus::Offline | FileStatus::Failed | FileStatus::Queued
            )
        {
            return Err(EngineError::Invalid(
                "only links that are queued, offline or failed can be replaced".into(),
            ));
        }
        if matches!(
            action,
            links::LinkAction::Redownload
                | links::LinkAction::Remove
                | links::LinkAction::Replace { .. }
        ) {
            links::release_sets(&self.e, &file).await?;
        }
        // Resume only touches paused, failed and waiting links: nothing of theirs runs.
        if !matches!(action, links::LinkAction::Resume) {
            let completed = self.stop(|k, _| k == id).await;
            // Pausing a link that just finished: it's done, not paused.
            if matches!(action, links::LinkAction::Pause) && !completed.is_empty() {
                self.keep(completed).await;
                return Ok(());
            }
        }
        // Read again: stopping it may have changed it.
        let file = db::get_file(&self.e.db, id)
            .await?
            .ok_or(EngineError::NotFound)?;
        links::apply(&self.e, &file, &action).await?;
        if !matches!(action, links::LinkAction::Pause) {
            self.corrupt.remove(id);
        }
        let done = match &action {
            links::LinkAction::Pause => "paused".into(),
            links::LinkAction::Resume => "resumed".into(),
            links::LinkAction::Redownload => "downloading again from scratch".into(),
            links::LinkAction::Remove => "link removed".into(),
            links::LinkAction::Replace { url, .. } => format!("link replaced with {url}"),
        };
        let msg = format!("{}: {done}", file.name);
        self.e
            .log(Some(&file.package_id), LogLevel::Info, &msg)
            .await;
        // The last link went: so does the package.
        if let Some(p) = db::get_package(&self.e.db, &file.package_id).await?
            && p.files.is_empty()
        {
            self.remove(&p.id, true).await;
        }
        Ok(())
    }

    /// Cancels every running transfer and puts its file back to `status`.
    async fn stop_all(&mut self, status: FileStatus) {
        let ids: Vec<String> = self.running.keys().cloned().collect();
        for id in &ids {
            let _ = db::set_status(&self.e.db, id, status).await;
        }
        let completed = self.stop(|_, _| true).await;
        for id in &ids {
            self.e.emit_file(id).await;
        }
        self.keep(completed).await;
    }

    /// Cancels matching transfers and waits until they've saved their progress. Returns those
    /// that had completed already: pausing keeps them, redownloading doesn't.
    async fn stop(&mut self, matches: impl Fn(&str, &Running) -> bool) -> Vec<(String, Completed)> {
        let stopped: Vec<(String, Running)> =
            self.running.extract_if(|k, r| matches(k, r)).collect();
        for (_, r) in &stopped {
            r.cancel.cancel();
        }
        let mut completed = Vec::new();
        for (id, r) in stopped {
            let mut handle = r.handle;
            if tokio::time::timeout(Duration::from_secs(10), &mut handle)
                .await
                .is_err()
            {
                // It must not write anything after the command that stopped it.
                tracing::warn!(file = id, "a transfer did not stop within 10s; aborting it");
                handle.abort();
                let _ = handle.await;
            }
            if let Some(done) = r.completed.lock().unwrap().take() {
                completed.push((id, done));
            }
        }
        completed
    }
}

fn list_dirs(dirs: &[PathBuf]) -> String {
    dirs.iter()
        .map(|d| d.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn backoff_secs(retries: i64) -> i64 {
    (10 * 2i64.pow((retries - 1).clamp(0, 10) as u32)).min(600)
}

/// Stores the progress, unless the transfer hasn't got to the file yet: what an earlier attempt
/// stored still holds then.
async fn save(e: &Inner, file_id: &str, t: &Transfer) {
    if !t.started() {
        return;
    }
    if let Err(err) = db::save_progress(&e.db, file_id, t.bytes_done() as i64, &t.chunk_map()).await
    {
        tracing::warn!(file = file_id, "saving progress: {err}");
    }
}

/// Probes, prepares the `.part` file (resuming when possible), transfers and renames.
async fn download(
    e: &Inner,
    file: &FileView,
    dir_name: &str,
    transfer: Arc<Transfer>,
    cancel: CancellationToken,
    buckets: Vec<Arc<crate::engine::Bucket>>,
    max_conns: u32,
) -> Result<Completed, DlError> {
    // Direct links expire quickly, so every attempt resolves a fresh one.
    let ctx = holsdir_hosters::Ctx {
        countdown_until: transfer.countdown_until.clone(),
        ..e.ctx.clone()
    };
    let resolved = tokio::select! {
        _ = cancel.cancelled() => return Err(DlError::Cancelled),
        r = router::resolve(e, &ctx, file) => r?,
    };
    db::set_route(&e.db, &file.id, &resolved.route).await?;
    let link = resolved.link;
    // A probe would use up a single-use link: size and ranges are only known from the download's
    // own answer. Assumed here, so what an earlier attempt left is kept; the transfer checks.
    let probe = if link.single_use {
        // A link pasted as a replacement was never checked: without its name, an archive's volume
        // would be saved under a made-up one and not be found.
        let info = match file.online {
            Some(_) => None,
            None => tokio::select! {
                _ = cancel.cancelled() => return Err(DlError::Cancelled),
                i = router::check_one(e, file) => i,
            },
        };
        let (filename, checked) = info.map_or((None, None), |i| (i.name, i.size));
        let size = link.size.or(file.size.map(|s| s as u64)).or(checked);
        http::Probe {
            size,
            ranges: size.is_some(),
            filename,
            page: false,
        }
    } else {
        tokio::select! {
            _ = cancel.cancelled() => return Err(DlError::Cancelled),
            p = http::probe(&e.client, &link.url, &link.headers) => p?,
        }
    };
    let name = http::sanitize(
        probe
            .filename
            .as_ref()
            .or(link.name.as_ref())
            .unwrap_or(&file.name),
    );
    if probe.page && !http::may_be_page(&name) {
        return Err(DlError::Temporary(http::PAGE_INSTEAD.into()));
    }
    // The tightest of: settings, hoster plugin, this particular link.
    let max_conns = [max_conns, resolved.limits.max_conns, link.max_conns]
        .into_iter()
        .filter(|&c| c > 0)
        .min()
        .unwrap_or(1);
    let size = probe.size.map(|s| s as i64);

    // Sanitized when the package was made; joined unchecked it could point anywhere.
    if !guard::is_plain_name(dir_name) {
        return Err(DlError::Fatal(format!(
            "unusable package folder name {dir_name:?}"
        )));
    }
    // Next to the user's own folders: one that exists by this name and isn't ours is refused,
    // or removing the package would delete it.
    let dir: PathBuf = e.download_dir().join(dir_name);
    guard::claim_dir(&dir, &file.package_id).await?;
    let part = dir.join(format!("{name}.part"));

    // Resume only if the server still serves the same file and our .part matches it.
    let same_file =
        probe.ranges && file.resumable && name == file.name && size.is_some() && size == file.size;
    let saved = if same_file {
        db::load_chunks(&e.db, &file.id).await?
    } else {
        Vec::new()
    };
    let part_ok = tokio::fs::metadata(&part)
        .await
        .is_ok_and(|m| Some(m.len() as i64) == size);
    if !saved.is_empty() && part_ok {
        tracing::debug!(file = file.id, "resuming from {} chunks", saved.len());
        transfer.restore(&saved);
    } else if file.bytes_done > 0 {
        // Before the file on disk starts over, or a crash would leave the old chunk map for it.
        db::clear_progress(&e.db, &file.id).await?;
    }

    db::set_file_meta(&e.db, &file.id, &name, size, probe.ranges).await?;
    e.emit_file(&file.id).await;

    let job = Arc::new(Job {
        client: e.client.clone(),
        url: link.url,
        headers: link.headers,
        path: part.clone(),
        size: probe.size,
        ranges: probe.ranges,
        single_use: link.single_use,
        max_conns,
        buckets,
        cancel: cancel.clone(),
    });
    transfer.set_started();
    let size = transfer::run(job, transfer.clone()).await?;
    if size == 0 {
        return Err(DlError::Temporary(http::EMPTY_FILE.into()));
    }
    let (name, turn) = finalize(e, file, &part, &dir, &name, &transfer, &cancel).await?;
    Ok(Completed { name, size, turn })
}

/// Checks the finished `.part` against the package's checksums, then gives it its name (never
/// replacing a file). Returns the name it got. In this order, so a stop while checking leaves a
/// `.part` to go on from, not a file the next download has to dodge with a " (2)".
async fn finalize(
    e: &Inner,
    file: &FileView,
    part: &Path,
    dir: &Path,
    name: &str,
    transfer: &Transfer,
    cancel: &CancellationToken,
) -> Result<(String, verify::Turn), DlError> {
    transfer.set_verifying(true);
    // Hashing a big file takes a while: a stop must not wait for it.
    let checked = tokio::select! {
        _ = cancel.cancelled() => return Err(DlError::Cancelled),
        r = verify::after_download(e, &file.package_id, dir, name, part) => r,
    };
    transfer.set_verifying(false);
    let turn = match checked {
        Ok(turn) => turn,
        Err(msg) => {
            if let Ok(Some(p)) = db::get_package(&e.db, &file.package_id).await
                && let Err(err) = e.remove_package_file(&p, part).await
            {
                tracing::warn!("removing {}: {err}", part.display());
            }
            return Err(DlError::Corrupt(msg));
        }
    };

    let mut target = dir.join(name);
    let mut n = 1;
    loop {
        match guard::rename_new(part, &target).await {
            Ok(()) => break,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => {
                n += 1;
                target = dir.join(numbered(name, n));
            }
            Err(err) => return Err(err.into()),
        }
    }
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string());
    Ok((name, turn))
}

/// "a.rar", 2 -> "a (2).rar"
fn numbered(name: &str, n: u32) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({n}).{ext}"),
        _ => format!("{name} ({n})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(backoff_secs(1), 10);
        assert_eq!(backoff_secs(2), 20);
        assert_eq!(backoff_secs(4), 80);
        assert_eq!(backoff_secs(20), 600);
    }

    #[test]
    fn numbering() {
        assert_eq!(numbered("a.rar", 2), "a (2).rar");
        assert_eq!(numbered("noext", 3), "noext (3)");
    }
}
