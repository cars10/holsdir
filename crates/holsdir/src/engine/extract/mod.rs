//! Extraction: archive sets start as soon as all their parts are downloaded, run in a
//! bounded worker pool, try known passwords, extract nested archives, then clean up.

pub mod sets;
pub mod sevenzip;
pub mod volume;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use crate::db::{archives, packages as db};
use crate::events::Event;
use crate::model::{ArchiveStatus, ArchiveView, FileStatus, LogLevel, PackageView};
use crate::settings::Cleanup;
use sevenzip::{Entry, Error, NO_PASSWORD, SevenZip};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::engine::{Cmd, Inner, guard, hooks, human, package};

/// Archive bombs: a package may unpack to this many times its download size, over all its
/// archives and the ones inside them. Videos barely compress, disk images can reach 20 times.
const MAX_RATIO: u64 = 50;
/// Small packages may unpack to this much whatever the ratio.
pub(crate) const ALWAYS_ALLOWED: u64 = 10 << 30;
/// Files a package may unpack to.
const MAX_FILES: u64 = 200_000;

/// What package `p` may still unpack, without what the set `id` itself unpacked before:
/// (bytes, files).
// shortcut: sets of one package extracting at the same time don't see each other's use, so it can
// go over by up to max_parallel_extractions times; reserve the bytes up front if that matters.
fn allowance(p: &PackageView, id: &str, always_allowed: u64) -> (u64, u64) {
    let sum = |v: &mut dyn Iterator<Item = Option<i64>>| {
        v.flatten()
            .fold(0u64, |n, x| n.saturating_add(x.max(0) as u64))
    };
    let done = p.files.iter().filter(|f| f.status == FileStatus::Done);
    let downloaded = sum(&mut done.map(|f| f.size));
    let others = || p.archives.iter().filter(|a| a.id != id);
    let bytes = downloaded.saturating_mul(MAX_RATIO).max(always_allowed);
    (
        bytes.saturating_sub(sum(&mut others().map(|a| a.extracted_bytes))),
        MAX_FILES.saturating_sub(sum(&mut others().map(|a| a.extracted_files))),
    )
}

#[derive(Default)]
pub(crate) struct ExtractState {
    pub notify: Arc<Notify>,
    /// Running sets: id -> (package id, stop signal).
    running: Mutex<HashMap<String, (String, CancellationToken)>>,
    /// Last percent of running sets, for the snapshot.
    pub progress: Mutex<HashMap<String, u8>>,
}

/// Stops the package's running extractions (7-Zip is killed) and waits until they ended, so
/// its folder can be deleted without 7-Zip writing into it again.
pub(crate) async fn cancel_package(e: &Inner, package_id: &str) {
    let ids: Vec<String> = {
        let running = e.extract.running.lock().unwrap();
        running
            .iter()
            .filter(|(_, (pkg, _))| pkg == package_id)
            .map(|(id, (_, cancel))| {
                cancel.cancel();
                id.clone()
            })
            .collect()
    };
    wait_stopped(package_id, "an extraction", || {
        let running = e.extract.running.lock().unwrap();
        ids.iter().any(|id| running.contains_key(id))
    })
    .await;
}

/// Waits (up to 10s) until cancelled work of a package ended.
pub(crate) async fn wait_stopped(package_id: &str, what: &str, running: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while running() {
        if std::time::Instant::now() > deadline {
            tracing::warn!(package = package_id, "{what} did not stop within 10s");
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Registers sets whose parts are all downloaded. One with a missing part isn't registered: the
/// missing file itself holds the package back.
pub(crate) async fn register_sets(e: &Inner, p: &PackageView) {
    register(e, p, false).await;
}

/// Like `register_sets`; `force` ignores the extract setting ("extract now").
/// Returns how many sets were new.
pub(crate) async fn register(e: &Inner, p: &PackageView, force: bool) -> usize {
    if (!force && !p.extract.unwrap_or_else(|| e.settings().extract)) || e.sevenzip.is_none() {
        return 0;
    }
    let mut new = 0;
    let status: HashMap<&str, FileStatus> = p
        .files
        .iter()
        .map(|f| (f.name.as_str(), f.status))
        .collect();
    let names: Vec<String> = p.files.iter().map(|f| f.name.clone()).collect();
    for set in sets::detect(&names) {
        if set
            .parts
            .iter()
            .any(|n| status.get(n.as_str()) != Some(&FileStatus::Done))
        {
            continue;
        }
        if archives::forget_incomplete(&e.db, &p.id, &set.parts)
            .await
            .unwrap_or(false)
        {
            e.emit_package(&p.id).await;
        }
        let Ok(Some(id)) = archives::create(&e.db, &p.id, &set.first, &set.parts, 0, None).await
        else {
            continue;
        };
        new += 1;
        emit(e, &id).await;
        e.extract.notify.notify_one();
    }
    new
}

/// Whether the package still holds archives nothing was extracted from: a part is missing, or
/// extracting failed.
pub(crate) fn has_unextracted(p: &PackageView) -> bool {
    let done = |n: &String| {
        p.files
            .iter()
            .any(|f| f.name == *n && f.status == FileStatus::Done)
    };
    let names: Vec<String> = p.files.iter().map(|f| f.name.clone()).collect();
    sets::detect(&names)
        .iter()
        .any(|s| s.parts.iter().any(done) && !s.parts.iter().all(done))
        || !package::failed_archives(p).is_empty()
}

async fn emit(e: &Inner, id: &str) {
    let _emitting = e.emitting.lock().await;
    if let Ok(Some(archive)) = archives::get(&e.db, id).await {
        e.bus.send(Event::Archive { archive });
    }
}

/// Starts pending sets while slots are free; runs until the engine is dropped.
pub(crate) async fn worker(engine: Weak<Inner>) {
    // Hold only the Notify between rounds, so the engine can be dropped.
    let Some(notify) = engine.upgrade().map(|e| e.extract.notify.clone()) else {
        return;
    };
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        {
            let Some(e) = engine.upgrade() else { return };
            schedule(&e).await;
        }
        tokio::select! {
            _ = notified => {}
            _ = tokio::time::sleep(Duration::from_secs(30)) => {}
        }
    }
}

async fn schedule(e: &Arc<Inner>) {
    let Some(tool) = e.sevenzip.clone() else {
        return;
    };
    let max = e.settings().max_parallel_extractions.max(1) as usize;
    let Ok(pending) = archives::pending(&e.db).await else {
        return;
    };
    for set in pending {
        let cancel = CancellationToken::new();
        {
            let mut running = e.extract.running.lock().unwrap();
            if running.len() >= max {
                return;
            }
            if running.contains_key(&set.id) {
                continue;
            }
            running.insert(set.id.clone(), (set.package_id.clone(), cancel.clone()));
        }
        let (e, tool, cancel) = (e.clone(), tool.clone(), cancel.clone());
        tokio::spawn(async move {
            let id = set.id.clone();
            run_set(&e, &tool, set, &cancel).await;
            e.extract.running.lock().unwrap().remove(&id);
            e.extract.progress.lock().unwrap().remove(&id);
            e.extract.notify.notify_one();
        });
    }
}

enum Outcome {
    Done {
        entries: Vec<Entry>,
        bytes: u64,
        password: Option<String>,
    },
    NeedsPassword,
    Failed(String),
}

async fn run_set(e: &Inner, tool: &SevenZip, set: ArchiveView, cancel: &CancellationToken) {
    let Ok(Some(p)) = db::get_package(&e.db, &set.package_id).await else {
        return;
    };
    // Listed as pending a moment ago; a link redownload may have forgotten it since.
    if !archives::claim(&e.db, &set.id).await.unwrap_or(false) {
        return;
    }
    emit(e, &set.id).await;
    let started = std::time::Instant::now();

    // Downloaded archives sit in the package dir; nested ones were extracted into the output dir.
    // shortcut: changing extract_dir while a nested set waits makes it "not found"; retry fixes it.
    let out = e.extract_dir(&p);
    e.log(
        Some(&p.id),
        LogLevel::Info,
        &format!("extracting {} into {}", set.first_part, out.display()),
    )
    .await;
    let dir = if set.depth == 0 {
        e.package_dir(&p)
    } else {
        out.clone()
    };
    let first = dir.join(&set.first_part);
    // The package folder is ours; a separate extraction folder must be one we created.
    let ready = if out == e.package_dir(&p) {
        tokio::fs::create_dir_all(&out).await
    } else if !guard::is_plain_name(&p.dir_name) {
        Err(std::io::Error::other("package has no usable folder name"))
    } else {
        match guard::claim_dir(&out, &p.id).await {
            Ok(()) => db::set_extract_path(&e.db, &p.id, &out.display().to_string())
                .await
                .map_err(std::io::Error::other),
            Err(err) => Err(err),
        }
    };
    // A cancel comes from removing or redownloading the package, which takes care of the set
    // and the folder. It stops 7-Zip and organizing; the cleanup between them is quick.
    let outcome = match ready {
        Ok(()) => tokio::select! {
            _ = cancel.cancelled() => return,
            o = extract(e, tool, &p, &set, &first, &out) => o,
        },
        Err(err) => Outcome::Failed(format!("extract dir {}: {err}", out.display())),
    };

    match outcome {
        Outcome::Done {
            entries,
            bytes,
            password,
        } => {
            // Cleanup and moving into the library can take minutes (a copy across drives).
            let _ = archives::set_status(&e.db, &set.id, ArchiveStatus::Organizing, None).await;
            emit(e, &set.id).await;
            if let Some(pw) = &password {
                let _ = archives::password_used(&e.db, pw).await;
            }
            let files = entries.iter().filter(|x| !x.is_dir);
            let file_count = files.count();
            let _ = archives::set_extracted(
                &e.db,
                &set.id,
                &out.display().to_string(),
                bytes as i64,
                file_count as i64,
            )
            .await;
            let took = started.elapsed();
            cleanup(e, &p, &set, &dir).await;
            let nested = register_nested(e, &p, &set, &out, &entries).await;
            // Still active here, so the package can't finish (and move) while its videos are
            // organized.
            let paths: Vec<String> = entries
                .iter()
                .filter(|x| !x.is_dir)
                .map(|x| x.path.replace('\\', "/"))
                .collect();
            crate::engine::organize::early(e, &p, &out, &paths, cancel).await;
            if cancel.is_cancelled() {
                return;
            }
            let _ = archives::set_status(&e.db, &set.id, ArchiveStatus::Done, None).await;
            // Whether one was needed, never which: logs get shared, e.g. in bug reports.
            let mut note = match password {
                Some(_) => ", with a password".to_string(),
                None => String::new(),
            };
            if nested > 0 {
                note.push_str(&format!("; {nested} nested archive(s) queued"));
            }
            e.log(
                Some(&p.id),
                LogLevel::Info,
                &format!(
                    "extracted {}: {} file(s), {} in {}{note}",
                    set.first_part,
                    file_count,
                    human::bytes(bytes),
                    human::duration(took),
                ),
            )
            .await;
            hooks::fire(
                e,
                "extraction_done",
                Some(&p),
                &[("archive", set.first_part.clone())],
            );
        }
        Outcome::NeedsPassword => {
            let msg = "no known password works; set the package password and retry";
            let _ =
                archives::set_status(&e.db, &set.id, ArchiveStatus::NeedsPassword, Some(msg)).await;
            e.log(
                Some(&p.id),
                LogLevel::Warn,
                &format!("{}: {msg}", set.first_part),
            )
            .await;
            hooks::fire(
                e,
                "extraction_failed",
                Some(&p),
                &[
                    ("archive", set.first_part.clone()),
                    ("reason", "password".into()),
                ],
            );
        }
        Outcome::Failed(msg) => {
            let _ = archives::set_status(&e.db, &set.id, ArchiveStatus::Failed, Some(&msg)).await;
            e.log(
                Some(&p.id),
                LogLevel::Error,
                &format!("{}: {msg}", set.first_part),
            )
            .await;
            hooks::fire(
                e,
                "extraction_failed",
                Some(&p),
                &[("archive", set.first_part.clone()), ("reason", msg)],
            );
        }
    }
    emit(e, &set.id).await;

    let _ = e.cmd.send(Cmd::Extracted(p.id));
}

/// Picks a password and extracts into `out`.
async fn extract(
    e: &Inner,
    tool: &SevenZip,
    p: &PackageView,
    set: &ArchiveView,
    first: &Path,
    out: &Path,
) -> Outcome {
    if !first.is_file() {
        return Outcome::Failed(format!("{} not found", set.first_part));
    }
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(Some(pw)) = db::package_password(&e.db, &p.id).await {
        candidates.push(pw);
    }
    for pw in archives::passwords(&e.db).await.unwrap_or_default() {
        if !candidates.contains(&pw) {
            candidates.push(pw);
        }
    }

    // Listing works without a password unless the file names are encrypted too.
    let (entries, password) = match tool.list(first, NO_PASSWORD).await {
        Ok(entries) => {
            let encrypted = entries
                .iter()
                .filter(|x| x.encrypted && !x.is_dir)
                .min_by_key(|x| x.size);
            let password = match encrypted {
                None => None,
                Some(probe) => {
                    let mut found = None;
                    for pw in &candidates {
                        if tool.test(first, pw, &probe.path).await.is_ok() {
                            found = Some(pw.clone());
                            break;
                        }
                    }
                    match found {
                        Some(pw) => Some(pw),
                        None => return Outcome::NeedsPassword,
                    }
                }
            };
            (entries, password)
        }
        Err(Error::WrongPassword) => {
            let mut found = None;
            for pw in &candidates {
                if let Ok(entries) = tool.list(first, pw).await {
                    found = Some((entries, pw.clone()));
                    break;
                }
            }
            match found {
                Some((entries, pw)) => (entries, Some(pw)),
                None => return Outcome::NeedsPassword,
            }
        }
        Err(Error::Failed(msg)) => return Outcome::Failed(msg),
    };

    if let Some(bad) = sevenzip::unsafe_entry(&entries) {
        return Outcome::Failed(format!("refusing archive with unsafe path: {}", bad.path));
    }

    // The sizes listed can be wrong, so 7-Zip is also watched while it runs.
    let (max_bytes, max_files) = allowance(p, &set.id, e.extract_always_allowed);
    let listed = entries
        .iter()
        .filter(|x| !x.is_dir)
        .fold(0u64, |n, x| n.saturating_add(x.size));
    // Folders count too: each is something to create.
    if entries.len() as u64 > max_files {
        return Outcome::Failed(format!("too many files in the archive ({})", entries.len()));
    }
    if listed > max_bytes {
        return Outcome::Failed(format!(
            "would unpack to {}, far more than was downloaded: looks like an archive bomb",
            sevenzip::size(listed)
        ));
    }
    let min_free = e.settings().extract_min_free;
    if let Some(free) = sevenzip::free_space(out)
        && listed.saturating_add(min_free) > free
    {
        return Outcome::Failed(format!(
            "not enough disk space: unpacks to {}, {} free, {} must stay free",
            sevenzip::size(listed),
            sevenzip::size(free),
            sevenzip::size(min_free)
        ));
    }

    let (bus, set_id, pkg_id) = (e.bus.clone(), set.id.clone(), p.id.clone());
    let progress = |percent: u8| {
        e.extract
            .progress
            .lock()
            .unwrap()
            .insert(set_id.clone(), percent);
        bus.send(Event::ArchiveProgress {
            id: set_id.clone(),
            package_id: pkg_id.clone(),
            percent,
        });
    };
    // A crash or restart cut the last run short: what it wrote is incomplete.
    for path in archives::unpacking(&e.db, &set.id)
        .await
        .unwrap_or_default()
    {
        if let Err(err) = e.remove_package_file(p, Path::new(&path)).await {
            tracing::warn!("removing {path}: {err}");
        }
    }
    // What isn't there yet goes again if the run fails: a retry would otherwise put renamed
    // copies (-aou) next to half-written files.
    let fresh: Vec<std::path::PathBuf> = entries
        .iter()
        .filter(|x| !x.is_dir)
        .map(|x| x.path.replace('\\', "/"))
        .filter(|x| guard::is_plain_relative(x))
        .map(|x| out.join(x))
        .filter(|x| !x.exists())
        .collect();
    let paths: Vec<String> = fresh.iter().map(|f| f.display().to_string()).collect();
    if let Err(err) = archives::set_unpacking(&e.db, &set.id, &paths).await {
        return Outcome::Failed(err.to_string());
    }
    let res = tool
        .extract(
            first,
            password.as_deref().unwrap_or(NO_PASSWORD),
            out,
            e.settings().extract_threads,
            e.settings().extract_priority,
            max_bytes,
            min_free,
            progress,
        )
        .await;
    if res.is_err() {
        for path in &fresh {
            if let Err(err) = e.remove_package_file(p, path).await {
                tracing::warn!("removing {}: {err}", path.display());
            }
        }
    }
    match res {
        Ok(()) => {
            // Counted against the package's allowance, so not just what the archive claims.
            let on_disk = fresh
                .iter()
                .filter_map(|f| std::fs::symlink_metadata(f).ok())
                .map(|m| m.len())
                .sum();
            Outcome::Done {
                entries,
                bytes: listed.max(on_disk),
                password,
            }
        }
        Err(Error::WrongPassword) => Outcome::NeedsPassword,
        Err(Error::Failed(msg)) => Outcome::Failed(msg),
    }
}

async fn cleanup(e: &Inner, p: &PackageView, set: &ArchiveView, dir: &Path) {
    let mode = e.settings().extract_cleanup;
    if mode == Cleanup::Keep {
        return;
    }
    let mut cleaned = 0;
    for part in archives::parts(&e.db, &set.id).await.unwrap_or_default() {
        if !guard::is_plain_relative(&part) || !guard::is_plain_name(&p.dir_name) {
            let msg = format!("refused to clean up {part:?}: not a plain file name");
            e.log(Some(&p.id), LogLevel::Error, &msg).await;
            continue;
        }
        let path = dir.join(&part);
        let res = match mode {
            Cleanup::Delete => e.remove_package_file(p, &path).await,
            Cleanup::Trash if !e.owns_file(p, &path).await => {
                let msg = format!(
                    "refused to move {} to the trash: not this package's",
                    path.display()
                );
                e.log(Some(&p.id), LogLevel::Error, &msg).await;
                continue;
            }
            Cleanup::Trash => {
                let target = e
                    .download_dir()
                    .join(".trash")
                    .join(&p.dir_name)
                    .join(&part);
                match target.parent() {
                    Some(parent) => match tokio::fs::create_dir_all(parent).await {
                        Ok(()) => guard::rename_new(&path, &target).await,
                        Err(err) => Err(err),
                    },
                    None => Ok(()),
                }
            }
            Cleanup::Keep => Ok(()),
        };
        match res {
            Ok(()) => cleaned += 1,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                let msg = format!("cleanup of {} failed: {err}", path.display());
                e.log(Some(&p.id), LogLevel::Warn, &msg).await;
            }
        }
    }
    if cleaned > 0 {
        let msg = match mode {
            Cleanup::Trash => format!(
                "moved {cleaned} archive part(s) of {} to {}",
                set.first_part,
                e.download_dir().join(".trash").join(&p.dir_name).display()
            ),
            _ => format!("deleted {cleaned} archive part(s) of {}", set.first_part),
        };
        e.log(Some(&p.id), LogLevel::Info, &msg).await;
    }
}

/// Queues archives found among the extracted entries.
async fn register_nested(
    e: &Inner,
    p: &PackageView,
    set: &ArchiveView,
    dir: &Path,
    entries: &[Entry],
) -> usize {
    let depth = set.depth + 1;
    if depth > e.settings().extract_max_depth as i64 {
        return 0;
    }
    let paths: Vec<String> = entries
        .iter()
        .filter(|x| !x.is_dir)
        .map(|x| x.path.replace('\\', "/"))
        .collect();
    let mut count = 0;
    for nested in sets::detect(&paths) {
        if !nested.parts.iter().all(|part| dir.join(part).is_file()) {
            continue;
        }
        if let Ok(Some(id)) = archives::create(
            &e.db,
            &p.id,
            &nested.first,
            &nested.parts,
            depth,
            Some(&set.id),
        )
        .await
        {
            emit(e, &id).await;
            count += 1;
        }
    }
    if count > 0 {
        e.extract.notify.notify_one();
    }
    count
}
