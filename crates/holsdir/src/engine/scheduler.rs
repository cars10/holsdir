//! The scheduler loop. It owns the set of running transfers; everything that starts or
//! stops a transfer goes through it, so there are no races between commands.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::db::packages as db;
use crate::events::{Event, FileProgress, Progress};
use crate::model::{FileStatus, FileView, LogLevel};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::engine::error::DlError;
use crate::engine::transfer::{self, Job, Transfer};
use crate::engine::{Cmd, Inner, exists, hooks, http, package, router};

/// Running transfers persist their chunk map this often.
const PERSIST_EVERY: Duration = Duration::from_secs(3);

struct Running {
    package_id: String,
    hoster: String,
    cancel: CancellationToken,
    handle: JoinHandle<()>,
    transfer: Arc<Transfer>,
    last_session: u64,
    speed: f64,
}

struct Done {
    file_id: String,
    result: Result<(String, u64), DlError>,
}

pub(crate) struct Scheduler {
    e: Arc<Inner>,
    /// Packages that already had a file start (for the `download_started` hook).
    started: HashSet<String>,
    /// Whether anything ran since the queue was last empty (for the `queue_empty` hook).
    busy: bool,
    running: HashMap<String, Running>,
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
            started: HashSet::new(),
            busy: false,
            done_tx,
            done_rx,
            last_tick: Instant::now(),
            last_persist: Instant::now(),
        }
    }

    pub(crate) async fn run(mut self, mut cmds: mpsc::UnboundedReceiver<Cmd>) {
        let mut tick = self.ticker();
        loop {
            let retry_in = self.next_retry().await;
            let mut fill = false;
            tokio::select! {
                cmd = cmds.recv() => match cmd {
                    Some(Cmd::Wake) => fill = true,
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
                _ = tick.tick() => self.tick().await,
                _ = tokio::time::sleep(retry_in) => fill = true,
            }
            if fill && let Err(e) = self.fill().await {
                tracing::error!("scheduler: {e}");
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
        match db::next_retry_at(&self.e.db).await {
            Ok(Some(at)) => Duration::from_secs((at - crate::db::now()).max(0) as u64 + 1),
            _ => Duration::from_secs(3600),
        }
    }

    /// Starts queued files while the global and per-hoster limits allow.
    async fn fill(&mut self) -> sqlx::Result<()> {
        let s = self.e.settings();
        if s.paused {
            return Ok(());
        }
        if self.running.is_empty() && self.busy && db::runnable_files(&self.e.db).await?.is_empty()
        {
            let waiting = db::next_retry_at(&self.e.db).await?.is_some();
            if !waiting {
                self.busy = false;
                hooks::fire(&self.e, "queue_empty", None, &[]);
            }
        }
        let mut free = (s.max_parallel_downloads as usize).saturating_sub(self.running.len());
        if free == 0 {
            return Ok(());
        }
        let mut per_hoster: HashMap<String, u32> = HashMap::new();
        for r in self.running.values() {
            *per_hoster.entry(r.hoster.clone()).or_default() += 1;
        }
        let accounts = crate::db::accounts::list(&self.e.db).await?;
        for file in db::runnable_files(&self.e.db).await? {
            if free == 0 {
                break;
            }
            if self.running.contains_key(&file.id)
                || self.e.checking.lock().unwrap().contains(&file.id)
            {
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
        self.e.emit_file(&file.id).await;
        self.busy = true;
        if self.started.insert(file.package_id.clone())
            && let Some(p) = db::get_package(&self.e.db, &file.package_id).await?
        {
            hooks::fire(&self.e, "download_started", Some(&p), &[]);
        }

        let cancel = CancellationToken::new();
        let transfer = Arc::new(Transfer::default());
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
            if result.is_err() {
                save(&e, &file.id, &t).await;
            }
            let _ = done_tx.send(Done {
                file_id: file.id,
                result,
            });
        });
        self.running.insert(
            file_id,
            Running {
                package_id,
                hoster,
                cancel,
                handle,
                transfer,
                last_session: 0,
                speed: 0.0,
            },
        );
        Ok(true)
    }

    async fn finished(&mut self, done: Done) {
        let running = self.running.remove(&done.file_id);
        let was_running = running.is_some();
        let db = &self.e.db;
        let Ok(Some(file)) = db::get_file(db, &done.file_id).await else {
            return;
        };
        // An attempt that moved bytes earns a fresh retry budget: a long download may drop
        // many times and still get there.
        let retries = if running.is_some_and(|r| r.transfer.session_bytes() > 0) {
            1
        } else {
            file.retries + 1
        };
        // Some((name, ok)) when the file reached a final state.
        let mut settled: Option<(String, bool)> = None;
        let res = match done.result {
            Ok((name, size)) => {
                settled = Some((name.clone(), true));
                db::set_done(db, &file.id, &name, size as i64).await
            }
            // Whoever cancelled already set the status.
            Err(DlError::Cancelled) => return,
            Err(_) if !was_running => return,
            Err(DlError::Offline(s)) => {
                settled = Some((file.name.clone(), false));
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
            Err(DlError::Wait { secs, reason }) => {
                tracing::info!(file = file.id, "waiting {secs}s: {reason}");
                db::set_waiting(
                    db,
                    &file.id,
                    file.retries,
                    crate::db::now() + secs as i64,
                    &reason,
                )
                .await
            }
            Err(DlError::Network(msg)) => {
                let wait = backoff_secs(retries);
                tracing::info!(
                    file = file.id,
                    retries,
                    "network trouble, retrying in {wait}s: {msg}"
                );
                db::set_waiting(
                    db,
                    &file.id,
                    retries,
                    crate::db::now() + wait,
                    &format!("network: {msg}"),
                )
                .await
            }
            Err(DlError::Temporary(msg)) => {
                let max = self.e.settings().max_retries as i64;
                if retries > max {
                    settled = Some((file.name.clone(), false));
                    self.give_up(&file, &format!("gave up after {max} retries: {msg}"))
                        .await
                } else {
                    let wait = backoff_secs(retries);
                    tracing::info!(file = file.id, retries, "retrying in {wait}s: {msg}");
                    db::set_waiting(db, &file.id, retries, crate::db::now() + wait, &msg).await
                }
            }
        };
        if let Err(e) = res {
            tracing::error!(file = file.id, "saving result: {e}");
        }
        self.e.emit_file(&file.id).await;
        if let Some((name, ok)) = settled {
            package::file_settled(&self.e, &file.package_id, &name, ok).await;
        }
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
            // Light smoothing so the numbers don't jitter with every network burst.
            r.speed = if r.speed == 0.0 {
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
            });
        }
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
        self.stop(|r| r.package_id == package_id).await;
        for id in ids {
            self.e.emit_file(&id).await;
        }
    }

    async fn remove(&mut self, id: &str, delete_files: bool) -> bool {
        let Ok(Some(p)) = db::get_package(&self.e.db, id).await else {
            return false;
        };
        self.stop(|r| r.package_id == id).await;
        if let Err(e) = db::delete_package(&self.e.db, id).await {
            tracing::error!(package = id, "{e}");
            return false;
        }
        // An unfinished package's partial files are useless without it, so they always go.
        let dir = match p.finished_at {
            Some(_) => delete_files.then(|| self.e.package_dir(&p)),
            None => Some(self.e.incomplete_dir().join(&p.dir_name)),
        };
        if let Some(dir) = dir
            && let Err(e) = tokio::fs::remove_dir_all(&dir).await
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("removing {}: {e}", dir.display());
        }
        self.e
            .bus
            .send(Event::PackageRemoved { id: id.to_string() });
        true
    }

    async fn redownload(&mut self, id: &str, start: bool) -> bool {
        let Ok(Some(p)) = db::get_package(&self.e.db, id).await else {
            return false;
        };
        self.stop(|r| r.package_id == id).await;
        // Both: a finished package lives in the download dir, an unfinished one in .incomplete.
        let mut dirs = vec![self.e.incomplete_dir().join(&p.dir_name)];
        if p.finished_at.is_some() {
            dirs.push(self.e.package_dir(&p));
        }
        for dir in dirs {
            if let Err(e) = tokio::fs::remove_dir_all(&dir).await
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!("removing {}: {e}", dir.display());
            }
        }
        let status = if start {
            FileStatus::Queued
        } else {
            FileStatus::Paused
        };
        match db::reset_package(&self.e.db, id, status).await {
            Ok(true) => {}
            Ok(false) => return false,
            Err(e) => {
                tracing::error!(package = id, "{e}");
                return false;
            }
        }
        self.e
            .log(Some(id), LogLevel::Info, "redownloading from scratch")
            .await;
        self.e.emit_package(id).await;
        true
    }

    /// Cancels every running transfer and puts its file back to `status`.
    async fn stop_all(&mut self, status: FileStatus) {
        let ids: Vec<String> = self.running.keys().cloned().collect();
        for id in &ids {
            let _ = db::set_status(&self.e.db, id, status).await;
        }
        self.stop(|_| true).await;
        for id in &ids {
            self.e.emit_file(id).await;
        }
    }

    /// Cancels matching transfers and waits until they've saved their progress.
    async fn stop(&mut self, matches: impl Fn(&Running) -> bool) {
        let handles: Vec<JoinHandle<()>> = self
            .running
            .extract_if(|_, r| matches(r))
            .map(|(_, r)| {
                r.cancel.cancel();
                r.handle
            })
            .collect();
        for h in handles {
            if tokio::time::timeout(Duration::from_secs(10), h)
                .await
                .is_err()
            {
                tracing::warn!("a transfer did not stop within 10s");
            }
        }
    }
}

fn backoff_secs(retries: i64) -> i64 {
    (10 * 2i64.pow((retries - 1).clamp(0, 10) as u32)).min(600)
}

async fn save(e: &Inner, file_id: &str, t: &Transfer) {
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
) -> Result<(String, u64), DlError> {
    // Direct links expire quickly, so every attempt resolves a fresh one.
    let resolved = tokio::select! {
        _ = cancel.cancelled() => return Err(DlError::Cancelled),
        r = router::resolve(e, file) => r?,
    };
    db::set_route(&e.db, &file.id, &resolved.route).await?;
    let link = resolved.link;
    let probe = tokio::select! {
        _ = cancel.cancelled() => return Err(DlError::Cancelled),
        p = http::probe(&e.client, &link.url, &link.headers) => p?,
    };
    let name = probe
        .filename
        .or(link.name)
        .as_deref()
        .map(http::sanitize)
        .unwrap_or_else(|| file.name.clone());
    // The tightest of: settings, hoster plugin, this particular link.
    let max_conns = [max_conns, resolved.limits.max_conns, link.max_conns]
        .into_iter()
        .filter(|&c| c > 0)
        .min()
        .unwrap_or(1);
    let size = probe.size.map(|s| s as i64);

    let dir: PathBuf = e.incomplete_dir().join(dir_name);
    tokio::fs::create_dir_all(&dir).await?;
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
        max_conns,
        buckets,
        cancel,
    });
    let size = transfer::run(job, transfer).await?;

    let mut target = dir.join(&name);
    let mut i = 1;
    while exists(&target).await {
        i += 1;
        target = dir.join(numbered(&name, i));
    }
    tokio::fs::rename(&part, &target).await?;
    let final_name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or(name);
    Ok((final_name, size))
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
