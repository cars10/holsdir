//! Moves the bytes of one file: parallel range requests into a preallocated `.part` file,
//! a single stream when the server doesn't support ranges, or one request for everything
//! still missing when the link answers only once.
//!
//! Chunks are `[start, end)` byte ranges written up to `pos`. When a connection finishes
//! its chunk it takes over the back half of the largest remaining chunk, so the tail of a
//! download doesn't crawl along on one slow connection.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use reqwest::{Client, StatusCode};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::engine::bucket::Bucket;
use crate::engine::error::DlError;
use crate::engine::http;

/// Smallest chunk worth its own connection, and the smallest piece a steal leaves behind.
const MIN_CHUNK: u64 = 4 << 20;
/// Bytes buffered per connection before a disk write.
const WRITE_BUF: usize = 1 << 20;
/// Quick retries of a single chunk before the whole file is reported as failed.
const CHUNK_RETRIES: u32 = 3;

pub struct Chunk {
    pub start: u64,
    pos: AtomicU64,
    end: AtomicU64,
}

impl Chunk {
    fn new(start: u64, pos: u64, end: u64) -> Arc<Self> {
        Arc::new(Self {
            start,
            pos: AtomicU64::new(pos),
            end: AtomicU64::new(end),
        })
    }

    fn remaining(&self) -> u64 {
        self.end
            .load(Ordering::Acquire)
            .saturating_sub(self.pos.load(Ordering::Acquire))
    }

    /// Bytes of this chunk that are on disk. A stolen-from chunk may have written past
    /// its new end; those bytes are counted by the chunk that owns them now.
    fn done(&self) -> u64 {
        self.pos
            .load(Ordering::Acquire)
            .min(self.end.load(Ordering::Acquire))
            - self.start
    }
}

/// Progress of one file, shared with the scheduler for live stats and persistence.
#[derive(Default)]
pub struct Transfer {
    chunks: Mutex<Vec<Arc<Chunk>>>,
    /// Bytes written in single-stream mode; before the transfer starts, what an earlier attempt
    /// left.
    streamed: AtomicU64,
    /// The chunk map describes the file on disk. Until then (the hoster's countdown, the probe)
    /// it is empty, and saving it would throw away the progress of an earlier attempt.
    started: AtomicBool,
    /// Bytes written since this transfer started; the scheduler derives speed from it.
    session: AtomicU64,
    connections: AtomicU32,
    /// The bytes are in; the file is being checked against its checksum.
    verifying: AtomicBool,
    /// Set by the hoster plugin, see [`holsdir_hosters::Ctx`].
    pub countdown_until: Arc<AtomicI64>,
}

impl Transfer {
    /// For a file that has `bytes_done` from earlier attempts.
    pub fn new(bytes_done: u64) -> Self {
        Self {
            streamed: AtomicU64::new(bytes_done),
            ..Self::default()
        }
    }

    pub fn set_started(&self) {
        self.started.store(true, Ordering::Release);
    }

    pub fn started(&self) -> bool {
        self.started.load(Ordering::Acquire)
    }

    /// Seconds left of the hoster's countdown, 0 if there is none.
    pub fn countdown(&self) -> i64 {
        (self.countdown_until.load(Ordering::Relaxed) - crate::db::now()).max(0)
    }

    pub fn set_verifying(&self, on: bool) {
        self.verifying.store(on, Ordering::Relaxed);
    }

    pub fn verifying(&self) -> bool {
        self.verifying.load(Ordering::Relaxed)
    }

    /// Loads a saved chunk map `(start, pos, end)` to resume from.
    pub fn restore(&self, chunks: &[(i64, i64, i64)]) {
        *self.chunks.lock().unwrap() = chunks
            .iter()
            .map(|&(s, p, e)| Chunk::new(s as u64, p as u64, e as u64))
            .collect();
    }

    pub fn session_bytes(&self) -> u64 {
        self.session.load(Ordering::Relaxed)
    }

    pub fn bytes_done(&self) -> u64 {
        let chunks = self.chunks.lock().unwrap();
        if chunks.is_empty() {
            self.streamed.load(Ordering::Relaxed)
        } else {
            chunks.iter().map(|c| c.done()).sum()
        }
    }

    pub fn connections(&self) -> u32 {
        self.connections.load(Ordering::Relaxed)
    }

    /// The chunk map for persistence; empty in single-stream mode (not resumable).
    pub fn chunk_map(&self) -> Vec<(i64, i64, i64)> {
        self.chunks
            .lock()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c.start as i64,
                    (c.start + c.done()) as i64,
                    c.end.load(Ordering::Acquire) as i64,
                )
            })
            .collect()
    }

    /// How far the file is complete from its start on, going by the chunk map.
    fn prefix(&self) -> u64 {
        let mut chunks: Vec<(u64, u64, u64)> = self
            .chunks
            .lock()
            .unwrap()
            .iter()
            .map(|c| (c.start, c.start + c.done(), c.end.load(Ordering::Acquire)))
            .collect();
        chunks.sort_unstable();
        let mut prefix = 0;
        for (start, pos, end) in chunks {
            if start > prefix {
                break;
            }
            prefix = prefix.max(pos);
            if pos < end {
                break;
            }
        }
        prefix
    }

    fn has_chunks(&self) -> bool {
        !self.chunks.lock().unwrap().is_empty()
    }

    fn pending(&self) -> Vec<Arc<Chunk>> {
        self.chunks
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.remaining() > 0)
            .cloned()
            .collect()
    }

    /// Splits the largest remaining chunk and returns the new back half, if worth it.
    fn steal(&self, busy: &[Arc<Chunk>]) -> Option<Arc<Chunk>> {
        let mut chunks = self.chunks.lock().unwrap();
        let victim = busy.iter().max_by_key(|c| c.remaining())?;
        let (pos, end) = (
            victim.pos.load(Ordering::Acquire),
            victim.end.load(Ordering::Acquire),
        );
        if end.saturating_sub(pos) < 2 * MIN_CHUNK {
            return None;
        }
        let mid = pos + (end - pos) / 2;
        // If the victim races past `mid` before seeing the new end, both connections write
        // the same bytes to the same offsets, which is harmless.
        victim.end.store(mid, Ordering::Release);
        let stolen = Chunk::new(mid, mid, end);
        chunks.push(stolen.clone());
        Some(stolen)
    }
}

pub struct Job {
    pub client: Client,
    pub url: String,
    /// Extra headers the file server expects (cookies, referer).
    pub headers: Vec<(String, String)>,
    pub path: PathBuf,
    pub size: Option<u64>,
    pub ranges: bool,
    /// Not probed, so the download's own answer has to be checked.
    pub single_use: bool,
    pub max_conns: u32,
    pub buckets: Vec<Arc<Bucket>>,
    pub cancel: CancellationToken,
}

impl Job {
    fn request(&self) -> reqwest::RequestBuilder {
        self.headers
            .iter()
            .fold(self.client.get(&self.url), |r, (k, v)| r.header(k, v))
    }
}

/// Downloads into `job.path` and returns the final size. On error or cancel the progress in
/// `transfer` reflects what is on disk.
pub async fn run(job: Arc<Job>, transfer: Arc<Transfer>) -> Result<u64, DlError> {
    match job.size {
        Some(size) if job.single_use && size > 0 => run_single_use(job, transfer, size).await,
        Some(size) if job.ranges && size > 0 => run_ranged(job, transfer, size).await,
        _ => run_stream(job, transfer).await,
    }
}

async fn run_ranged(job: Arc<Job>, t: Arc<Transfer>, size: u64) -> Result<u64, DlError> {
    let path = job.path.clone();
    let resume = t.has_chunks();
    let file = tokio::task::spawn_blocking(move || -> std::io::Result<File> {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(!resume)
            .open(path)?;
        f.set_len(size)?;
        Ok(f)
    })
    .await
    .map_err(|e| DlError::Fatal(e.to_string()))??;
    let file = Arc::new(file);

    if !resume {
        let n = (job.max_conns.max(1) as u64)
            .min(size.div_ceil(MIN_CHUNK))
            .max(1);
        let step = size.div_ceil(n);
        *t.chunks.lock().unwrap() = (0..n)
            .map(|i| Chunk::new(i * step, i * step, ((i + 1) * step).min(size)))
            .collect();
    }

    let mut queue = t.pending();
    let mut busy: Vec<Arc<Chunk>> = Vec::new();
    let mut workers = JoinSet::new();
    let spawn = |workers: &mut JoinSet<_>, busy: &mut Vec<Arc<Chunk>>, chunk: Arc<Chunk>| {
        busy.push(chunk.clone());
        let (job, t, file) = (job.clone(), t.clone(), file.clone());
        workers.spawn(async move {
            t.connections.fetch_add(1, Ordering::Relaxed);
            let res = chunk_worker(&job, &t, &file, &chunk).await;
            t.connections.fetch_sub(1, Ordering::Relaxed);
            (chunk, res)
        });
    };

    let max = job.max_conns.max(1) as usize;
    while busy.len() < max {
        let Some(c) = queue.pop() else { break };
        spawn(&mut workers, &mut busy, c);
    }

    while let Some(joined) = workers.join_next().await {
        let (chunk, res) = joined.map_err(|e| DlError::Fatal(e.to_string()))?;
        busy.retain(|c| !Arc::ptr_eq(c, &chunk));
        if let Err(e) = res {
            job.cancel.cancel();
            workers.shutdown().await;
            return Err(e);
        }
        if let Some(next) = queue.pop().or_else(|| t.steal(&busy)) {
            spawn(&mut workers, &mut busy, next);
        }
    }

    if t.pending().is_empty() {
        tokio::task::spawn_blocking(move || file.sync_data())
            .await
            .map_err(|e| DlError::Fatal(e.to_string()))??;
        Ok(size)
    } else if job.cancel.is_cancelled() {
        Err(DlError::Cancelled)
    } else {
        Err(DlError::Network(
            "download ended with missing ranges".into(),
        ))
    }
}

async fn chunk_worker(
    job: &Job,
    t: &Transfer,
    file: &Arc<File>,
    chunk: &Chunk,
) -> Result<(), DlError> {
    let mut attempt = 0;
    loop {
        match fetch_range(job, t, file, chunk).await {
            Ok(()) => return Ok(()),
            Err(DlError::Temporary(msg) | DlError::Network(msg)) if attempt < CHUNK_RETRIES => {
                attempt += 1;
                tracing::debug!(url = %job.url, attempt, "chunk retry: {msg}");
                tokio::select! {
                    _ = job.cancel.cancelled() => return Err(DlError::Cancelled),
                    _ = tokio::time::sleep(Duration::from_secs(2 * attempt as u64)) => {}
                }
            }
            Err(e) => return Err(e),
        }
    }
}

async fn fetch_range(
    job: &Job,
    t: &Transfer,
    file: &Arc<File>,
    chunk: &Chunk,
) -> Result<(), DlError> {
    let pos = chunk.pos.load(Ordering::Acquire);
    let end = chunk.end.load(Ordering::Acquire);
    if pos >= end {
        return Ok(());
    }
    let req = job
        .request()
        .header(RANGE, format!("bytes={pos}-{}", end - 1));
    let res = tokio::select! {
        _ = job.cancel.cancelled() => return Err(DlError::Cancelled),
        r = req.send() => r?,
    };
    match res.status() {
        StatusCode::PARTIAL_CONTENT => {}
        StatusCode::OK => {
            return Err(DlError::Fatal(
                "server stopped honouring range requests".into(),
            ));
        }
        s => return Err(DlError::from_status(s)),
    }
    read_chunk(job, t, file, chunk, res).await
}

/// Writes an answer that starts at the chunk's position, up to the chunk's end.
async fn read_chunk(
    job: &Job,
    t: &Transfer,
    file: &Arc<File>,
    chunk: &Chunk,
    res: reqwest::Response,
) -> Result<(), DlError> {
    let mut pos = chunk.pos.load(Ordering::Acquire);
    let mut stream = res.bytes_stream();
    let mut buf = Vec::with_capacity(WRITE_BUF);
    loop {
        let item = tokio::select! {
            _ = job.cancel.cancelled() => None,
            item = stream.next() => Some(item),
        };
        let Some(item) = item else {
            write_at(t, file, &mut buf, &mut pos, chunk).await?;
            return Err(DlError::Cancelled);
        };
        let bytes = match item {
            Some(Ok(bytes)) => bytes,
            // What arrived before the drop is good: the next request goes on after it.
            Some(Err(e)) => {
                write_at(t, file, &mut buf, &mut pos, chunk).await?;
                return Err(e.into());
            }
            None => break,
        };
        for b in &job.buckets {
            b.acquire(bytes.len()).await;
        }
        // Before it would outgrow its allocation: growing copies it and doubles its size.
        if buf.len() + bytes.len() > WRITE_BUF {
            write_at(t, file, &mut buf, &mut pos, chunk).await?;
        }
        // The end can shrink while we run (another connection took the back half).
        let end = chunk.end.load(Ordering::Acquire);
        let room = end.saturating_sub(pos + buf.len() as u64) as usize;
        buf.extend_from_slice(&bytes[..bytes.len().min(room)]);
        if pos + buf.len() as u64 >= end {
            write_at(t, file, &mut buf, &mut pos, chunk).await?;
        }
        if pos >= end {
            return Ok(());
        }
    }
    write_at(t, file, &mut buf, &mut pos, chunk).await?;
    if pos >= chunk.end.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(DlError::Network("connection closed early".into()))
    }
}

/// Writes the buffer at `pos`, then advances the chunk. Progress only ever covers bytes
/// that reached the file, so a crash never leaves a hole behind a recorded position. The buffer
/// comes back empty, to be filled again.
async fn write_at(
    t: &Transfer,
    file: &Arc<File>,
    buf: &mut Vec<u8>,
    pos: &mut u64,
    chunk: &Chunk,
) -> Result<(), DlError> {
    if buf.is_empty() {
        return Ok(());
    }
    let data = std::mem::take(buf);
    let (f, at, n) = (file.clone(), *pos, data.len() as u64);
    *buf = tokio::task::spawn_blocking(move || f.write_all_at(&data, at).map(|()| data))
        .await
        .map_err(|e| DlError::Fatal(e.to_string()))??;
    buf.clear();
    *pos += n;
    chunk.pos.store(*pos, Ordering::Release);
    t.session.fetch_add(n, Ordering::Relaxed);
    Ok(())
}

/// A link that answers one request: asks for everything after what is on disk already, so a
/// dropped or paused download doesn't cost the hoster's free slot twice for the same bytes.
async fn run_single_use(job: Arc<Job>, t: Arc<Transfer>, size: u64) -> Result<u64, DlError> {
    let mut size = size;
    let pos = t.prefix().min(size);
    let path = job.path.clone();
    let file = tokio::task::spawn_blocking(move || -> std::io::Result<File> {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(pos == 0)
            .open(path)?;
        f.set_len(size)?;
        Ok(f)
    })
    .await
    .map_err(|e| DlError::Fatal(e.to_string()))??;
    let file = Arc::new(file);
    let mut chunk = Chunk::new(0, pos, size);
    *t.chunks.lock().unwrap() = vec![chunk.clone()];

    // Some links do answer again after a drop (JDownloader tries it too); if this one doesn't,
    // the drop is what gets reported.
    let mut dropped: Option<DlError> = None;
    let mut attempt = 0;
    while chunk.remaining() > 0 {
        let pos = chunk.pos.load(Ordering::Acquire);
        let req = job.request().header(RANGE, format!("bytes={pos}-"));
        let res = tokio::select! {
            _ = job.cancel.cancelled() => return Err(DlError::Cancelled),
            r = req.send() => match r {
                Ok(r) => r,
                Err(e) => return Err(dropped.unwrap_or(e.into())),
            },
        };
        // A refused link is used up or expired, which says nothing about the file.
        if !res.status().is_success() {
            let refused = format!("download link refused: HTTP {}", res.status());
            return Err(dropped.unwrap_or(DlError::Temporary(refused)));
        }
        if http::is_page(res.headers()) {
            return Err(dropped.unwrap_or(DlError::Temporary(http::PAGE_INSTEAD.into())));
        }
        // From where the answer starts, and how big the file is.
        let header = |name| res.headers().get(name).and_then(|v| v.to_str().ok());
        let (start, total) = if res.status() == StatusCode::PARTIAL_CONTENT {
            // Content-Range: bytes 100-999/1000
            let range = header(CONTENT_RANGE)
                .and_then(|v| v.trim().strip_prefix("bytes "))
                .and_then(|v| v.split_once('/'));
            let start = range
                .and_then(|(r, _)| r.split_once('-'))
                .and_then(|(s, _)| s.parse::<u64>().ok());
            (start, range.and_then(|(_, t)| t.parse::<u64>().ok()))
        } else {
            (Some(0), header(CONTENT_LENGTH).and_then(|v| v.parse().ok()))
        };
        let total = total.unwrap_or(size);
        // Not the bytes that are missing: start over with what the server sends, or, if that
        // isn't the beginning, with the next link.
        if start != Some(pos) || total != size {
            size = total;
            chunk = Chunk::new(0, 0, size);
            *t.chunks.lock().unwrap() = vec![chunk.clone()];
            let f = file.clone();
            tokio::task::spawn_blocking(move || f.set_len(size))
                .await
                .map_err(|e| DlError::Fatal(e.to_string()))??;
            if start != Some(0) {
                let msg = "the server sent another part of the file than asked for";
                return Err(DlError::Temporary(msg.into()));
            }
        }
        t.connections.store(1, Ordering::Relaxed);
        let result = read_chunk(&job, &t, &file, &chunk, res).await;
        t.connections.store(0, Ordering::Relaxed);
        match result {
            Ok(()) => break,
            Err(e @ (DlError::Temporary(_) | DlError::Network(_))) => {
                if attempt >= CHUNK_RETRIES {
                    return Err(e);
                }
                attempt += 1;
                dropped = Some(e);
                tokio::select! {
                    _ = job.cancel.cancelled() => return Err(DlError::Cancelled),
                    _ = tokio::time::sleep(Duration::from_secs(2 * attempt as u64)) => {}
                }
            }
            Err(e) => return Err(e),
        }
    }
    tokio::task::spawn_blocking(move || file.sync_data())
        .await
        .map_err(|e| DlError::Fatal(e.to_string()))??;
    Ok(size)
}

async fn run_stream(job: Arc<Job>, t: Arc<Transfer>) -> Result<u64, DlError> {
    t.chunks.lock().unwrap().clear();
    t.streamed.store(0, Ordering::Relaxed);
    let path = job.path.clone();
    let file = tokio::task::spawn_blocking(move || File::create(path))
        .await
        .map_err(|e| DlError::Fatal(e.to_string()))??;
    let file = Arc::new(file);

    let res = tokio::select! {
        _ = job.cancel.cancelled() => return Err(DlError::Cancelled),
        r = job.request().send() => r?,
    };
    if !res.status().is_success() {
        // A refused single-use link is used up or expired, which says nothing about the file.
        return Err(if job.single_use {
            DlError::Temporary(format!("download link refused: HTTP {}", res.status()))
        } else {
            DlError::from_status(res.status())
        });
    }
    if job.single_use && http::is_page(res.headers()) {
        return Err(DlError::Temporary(http::PAGE_INSTEAD.into()));
    }
    t.connections.store(1, Ordering::Relaxed);
    let result = async {
        let mut stream = res.bytes_stream();
        let mut buf = Vec::with_capacity(WRITE_BUF);
        let mut pos = 0u64;
        // A throwaway chunk keeps the write path identical to ranged mode.
        let progress = Chunk::new(0, 0, u64::MAX);
        loop {
            let item = tokio::select! {
                _ = job.cancel.cancelled() => return Err(DlError::Cancelled),
                item = stream.next() => item,
            };
            let Some(bytes) = item.transpose()? else {
                break;
            };
            for b in &job.buckets {
                b.acquire(bytes.len()).await;
            }
            if buf.len() + bytes.len() > WRITE_BUF {
                write_at(&t, &file, &mut buf, &mut pos, &progress).await?;
                t.streamed.store(pos, Ordering::Relaxed);
            }
            buf.extend_from_slice(&bytes);
        }
        write_at(&t, &file, &mut buf, &mut pos, &progress).await?;
        t.streamed.store(pos, Ordering::Relaxed);
        if let Some(size) = job.size
            && size != pos
        {
            return Err(DlError::Network(format!("got {pos} of {size} bytes")));
        }
        let f = file.clone();
        tokio::task::spawn_blocking(move || f.sync_data())
            .await
            .map_err(|e| DlError::Fatal(e.to_string()))??;
        Ok(pos)
    }
    .await;
    t.connections.store(0, Ordering::Relaxed);
    result
}

#[cfg(test)]
#[path = "../../tests/support/server.rs"]
mod server;

#[cfg(test)]
mod tests {
    use axum::http::{StatusCode, header};

    use super::*;

    const MB: u64 = 1 << 20;

    /// A finished or failed download of `size` bytes from `url`, and what is on disk then.
    async fn download(
        url: String,
        size: u64,
        saved: &[(i64, i64, i64)],
        single_use: bool,
    ) -> (Result<u64, DlError>, Arc<Transfer>, Vec<u8>) {
        let path = std::env::temp_dir().join(format!("holsdir-transfer-{}", crate::new_id()));
        // What an earlier attempt left on disk.
        let mut old = vec![0; size as usize];
        for &(start, pos, _) in saved {
            old[start as usize..pos as usize]
                .copy_from_slice(&server::pattern(start as u64..pos as u64));
        }
        std::fs::write(&path, old).unwrap();
        let t = Arc::new(Transfer::default());
        t.restore(saved);
        let job = Job {
            client: Client::new(),
            url,
            headers: vec![],
            path: path.clone(),
            size: Some(size),
            ranges: true,
            single_use,
            max_conns: 2,
            buckets: vec![],
            cancel: CancellationToken::new(),
        };
        let res = run(Arc::new(job), t.clone()).await;
        let data = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        (res, t, data)
    }

    #[test]
    fn stealing_takes_the_back_half_of_the_largest_chunk() {
        let t = Transfer::default();
        let mb = MB as i64;
        t.restore(&[(0, 4 * mb, 10 * mb), (10 * mb, 12 * mb, 32 * mb)]);
        t.steal(&t.pending()).unwrap();
        assert_eq!(
            t.chunk_map(),
            [
                (0, 4 * mb, 10 * mb),
                (10 * mb, 12 * mb, 22 * mb),
                (22 * mb, 22 * mb, 32 * mb)
            ]
        );
        assert_eq!(t.bytes_done(), 6 * MB, "stealing changes no progress");

        // Too little left to be worth a connection.
        t.restore(&[(0, 0, 8 * mb - 1)]);
        assert!(t.steal(&t.pending()).is_none());
        assert!(t.steal(&[]).is_none());
    }

    /// The connection may have written past the end it lost: those bytes are the thief's.
    #[test]
    fn bytes_past_a_stolen_end_count_once() {
        let t = Transfer::default();
        t.restore(&[(0, 70, 50), (50, 60, 100)]);
        assert_eq!(t.bytes_done(), 60);
        assert_eq!(t.chunk_map(), [(0, 50, 50), (50, 60, 100)]);
    }

    #[test]
    fn prefix_ends_at_the_first_gap() {
        for (chunks, want) in [
            (vec![], 0),
            (vec![(0, 30, 50), (50, 100, 100)], 30),
            (vec![(50, 70, 100), (0, 50, 50)], 70),
            (vec![(0, 50, 50), (50, 100, 100)], 100),
            (vec![(10, 50, 50)], 0),
        ] {
            let t = Transfer::default();
            t.restore(&chunks);
            assert_eq!(t.prefix(), want, "{chunks:?}");
        }
    }

    /// One chunk is almost done, so its connection steals from the other while that one runs.
    #[tokio::test]
    async fn stolen_chunks_leave_no_hole() {
        let (addr, stats) = server::spawn().await;
        let size = 20 * MB + 7;
        let url = format!("http://{addr}/file/{size}/a.bin?rate=20000000");
        let (mb, end) = (MB as i64, size as i64);
        let saved = [(0, mb - 1, mb), (mb, mb, end)];
        let (res, t, data) = download(url, size, &saved, false).await;
        assert_eq!(res.unwrap(), size);
        assert!(t.chunk_map().len() > 2, "nothing was stolen");
        assert_eq!(t.bytes_done(), size);
        assert!(data == server::pattern(0..size), "content differs");
        let served = stats.bytes_served.load(Ordering::Relaxed);
        assert!(served < size + 4 * MB, "{served} bytes served");
    }

    /// Writing a whole-file answer at a chunk's position would break the file.
    #[tokio::test]
    async fn a_server_that_stops_honouring_ranges_fails_the_download() {
        let (addr, _) = server::spawn().await;
        let url = format!("http://{addr}/file/1000/a.bin?norange=1");
        let (res, _, data) = download(url, 1000, &[(0, 400, 1000)], false).await;
        assert!(matches!(res, Err(DlError::Fatal(_))), "{res:?}");
        assert!(data[..400] == server::pattern(0..400), "progress was hit");
    }

    /// Not the bytes asked for, nor the start of the file: nothing of it can be used.
    #[tokio::test]
    async fn a_single_use_answer_from_elsewhere_is_not_written() {
        let answer = || async {
            let range = [(header::CONTENT_RANGE, "bytes 500-999/1000")];
            (StatusCode::PARTIAL_CONTENT, range, vec![1u8; 500])
        };
        let app = axum::Router::new().route("/", axum::routing::get(answer));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (res, t, data) = download(url, 1000, &[(0, 400, 1000)], true).await;
        assert!(matches!(res, Err(DlError::Temporary(_))), "{res:?}");
        assert_eq!(t.bytes_done(), 0, "starts over with the next link");
        assert!(data[500..] != [1u8; 500], "written anyway");
    }
}
