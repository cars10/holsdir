//! Link intake: text/links/DLC in, (staged) packages out.
//!
//! 1. extract URLs, expand folder links with crawlers
//! 2. match each link to a hoster plugin (unknown hosts are rejected)
//! 3. group into packages by archive set / base name, or use the given package name
//! 4. create the packages, then check links (name, size, online) in the background, each
//!    result sent as soon as it's in. Only links without any name are checked first, since
//!    grouping needs names.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::pin::pin;
use std::sync::LazyLock;
use std::time::Duration;

use crate::db::packages as db;
use crate::events::Event;
use crate::model::{FileStatus, LogLevel, PackageView};
use futures_util::{Stream, StreamExt, stream};
use holsdir_hosters::FileInfo;
use regex::Regex;
use serde::Serialize;
use utoipa::ToSchema;

use crate::engine::{Cmd, Engine, EngineError, Inner, exists, guard, http};

static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"https?://[^\s"'<>\[\]]+"#).unwrap());

const CRAWL_TIMEOUT: Duration = Duration::from_secs(60);
const CHECK_TIMEOUT: Duration = Duration::from_secs(45);
/// Link check calls running at once.
const CHECK_PARALLEL: usize = 6;

#[derive(Default)]
pub struct Intake {
    /// Free text; every http(s) URL in it is used.
    pub text: Option<String>,
    pub urls: Vec<String>,
    /// Puts everything into one package with this name.
    pub name: Option<String>,
    pub password: Option<String>,
    /// Skip staging. Defaults to the `auto_confirm` setting.
    pub autostart: Option<bool>,
    /// Extract archives; None follows the `extract` setting.
    pub extract: Option<bool>,
    /// Organize when finished; None follows the `organize` setting.
    pub organize: Option<bool>,
    /// Where the links came from, for the log ("Click'n'Load"); None: the API or the web UI.
    pub source: Option<&'static str>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct IntakeResult {
    pub packages: Vec<PackageView>,
    /// Links that were not added, with the reason.
    pub rejected: Vec<Rejected>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Rejected {
    pub url: String,
    pub reason: String,
}

/// Links still being collected (folders listed, names checked) before they become packages.
/// This waits on hosters or the DLC service, so clients get it as a live event.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct IntakeView {
    #[schema(format = Uuid)]
    pub id: String,
    /// Links given; 0 for a container that is still being decrypted.
    pub links: usize,
    /// The package name, if one was given.
    pub name: Option<String>,
    /// Its packages will wait for review on Add links (not started right away).
    pub staged: bool,
}

/// An intake running in the background; `finish` waits for its result.
pub struct Started {
    pub id: String,
    handle: tokio::task::JoinHandle<Result<IntakeResult, EngineError>>,
}

impl Started {
    pub async fn finish(self) -> Result<IntakeResult, EngineError> {
        self.handle.await.unwrap_or(Err(EngineError::Stopped))
    }
}

struct Entry {
    url: String,
    hoster: String,
    name: Option<String>,
    size: Option<u64>,
    online: Option<bool>,
}

/// All http(s) URLs in the text, in order, without duplicates.
pub fn extract_urls(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    URL.find_iter(text)
        .map(|m| {
            m.as_str()
                .trim_end_matches(['.', ',', ';', ')'])
                .to_string()
        })
        .filter(|u| seen.insert(u.clone()))
        .collect()
}

impl Engine {
    pub async fn add_links(&self, intake: Intake) -> Result<IntakeResult, EngineError> {
        self.start_links(intake)?.finish().await
    }

    /// Validates the links, then collects them in the background (see `IntakeView`).
    pub fn start_links(&self, intake: Intake) -> Result<Started, EngineError> {
        let mut urls = intake
            .urls
            .iter()
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
            .collect::<Vec<_>>();
        if let Some(text) = &intake.text {
            urls.extend(extract_urls(text));
        }
        if urls.is_empty() {
            return Err(EngineError::Invalid("no links found".into()));
        }
        let view = IntakeView {
            id: crate::new_id(),
            links: urls.len(),
            name: intake.name.clone().filter(|n| !n.trim().is_empty()),
            staged: self.staged(intake.autostart),
        };
        let source = match intake.source {
            Some(s) => format!(" from {s}"),
            None => String::new(),
        };
        let label = format!("{} link(s){source}", urls.len());
        let this = self.clone();
        Ok(self.track(view, label, async move {
            let (entries, rejected) = this
                .collect(urls, intake.password.as_deref(), intake.name.as_deref())
                .await;
            let groups = group(entries, intake.name.as_deref());
            let packages = this
                .create(
                    groups,
                    intake.password.as_deref(),
                    intake.autostart,
                    (intake.extract, intake.organize),
                    &source,
                )
                .await?;
            Ok(IntakeResult { packages, rejected })
        }))
    }

    /// Imports a DLC container: one package per container package.
    pub async fn add_dlc(
        &self,
        content: &str,
        autostart: Option<bool>,
        overrides: (Option<bool>, Option<bool>),
    ) -> Result<IntakeResult, EngineError> {
        self.start_dlc(content, autostart, overrides).finish().await
    }

    /// Decrypts and collects the container in the background (see `IntakeView`).
    pub fn start_dlc(
        &self,
        content: &str,
        autostart: Option<bool>,
        overrides: (Option<bool>, Option<bool>),
    ) -> Started {
        let view = IntakeView {
            id: crate::new_id(),
            links: 0,
            name: None,
            staged: self.staged(autostart),
        };
        let this = self.clone();
        let content = content.to_string();
        self.track(view, "a DLC container".into(), async move {
            let e = &this.inner;
            let dlc = holsdir_hosters::dlc::decrypt(&e.ctx, &e.dlc_service, &content)
                .await
                .map_err(|err| EngineError::Invalid(err.to_string()))?;
            let mut result = IntakeResult {
                packages: Vec::new(),
                rejected: Vec::new(),
            };
            for p in dlc {
                let urls = p.files.into_iter().map(|f| f.url).collect();
                let (entries, rejected) = this.collect(urls, None, p.name.as_deref()).await;
                result.rejected.extend(rejected);
                let groups = group(entries, p.name.as_deref());
                let created = this
                    .create(groups, None, autostart, overrides, " from a DLC container")
                    .await?;
                result.packages.extend(created);
            }
            Ok(result)
        })
    }

    fn staged(&self, autostart: Option<bool>) -> bool {
        !autostart.unwrap_or(self.inner.settings().auto_confirm)
    }

    /// Announces the intake, runs it in its own task (so it finishes even when the client that
    /// started it goes away) and announces the outcome. Its packages arrive before `IntakeDone`.
    fn track(
        &self,
        view: IntakeView,
        label: String,
        work: impl Future<Output = Result<IntakeResult, EngineError>> + Send + 'static,
    ) -> Started {
        let e = self.inner.clone();
        let id = view.id.clone();
        e.intakes.lock().unwrap().insert(id.clone(), view.clone());
        e.bus.send(Event::Intake { intake: view });
        let handle = tokio::spawn({
            let id = id.clone();
            async move {
                let res = work.await;
                log_intake(&e, &label, &res).await;
                e.intakes.lock().unwrap().remove(&id);
                let (rejected, error) = match &res {
                    Ok(r) => (r.rejected.clone(), None),
                    Err(err) => (Vec::new(), Some(err.to_string())),
                };
                e.bus.send(Event::IntakeDone {
                    id,
                    rejected,
                    error,
                });
                res
            }
        });
        Started { id, handle }
    }

    /// Expands folders and matches plugins. Links are checked here only when grouping needs
    /// their names (no package name given and some link has no name).
    async fn collect(
        &self,
        urls: Vec<String>,
        password: Option<&str>,
        package_name: Option<&str>,
    ) -> (Vec<Entry>, Vec<Rejected>) {
        let e = &self.inner;
        let mut rejected = Vec::new();

        // Expand folders.
        let mut links: Vec<(String, Option<String>, Option<u64>)> = Vec::new();
        for url in urls {
            match e.registry.crawler_for(&url) {
                Some(crawler) => {
                    match tokio::time::timeout(CRAWL_TIMEOUT, crawler.crawl(&e.ctx, &url, password))
                        .await
                    {
                        Ok(Ok(files)) if !files.is_empty() => {
                            links.extend(files.into_iter().map(|f| (f.url, f.name, f.size)))
                        }
                        Ok(Ok(_)) => rejected.push(Rejected {
                            url,
                            reason: "folder is empty".into(),
                        }),
                        Ok(Err(err)) => rejected.push(Rejected {
                            url,
                            reason: err.to_string(),
                        }),
                        Err(_) => rejected.push(Rejected {
                            url,
                            reason: "folder listing timed out".into(),
                        }),
                    }
                }
                None => links.push((url, None, None)),
            }
        }

        // Match plugins.
        let mut seen = HashSet::new();
        let mut entries = Vec::new();
        for (url, name, size) in links {
            let Some(hoster) = e.registry.hoster_for(&url) else {
                rejected.push(Rejected {
                    url,
                    reason: "no plugin for this host".into(),
                });
                continue;
            };
            // Normalizing may drop the file name from the link; keep it as a fallback.
            // Without an extension it's more likely the link's id (ddownload.com/hwoeik28w1kc), and
            // the parts of an archive would each get a package of their own.
            let name = name.or_else(|| http::url_filename(&url).filter(|n| n.contains('.')));
            let url = hoster.normalize(&url);
            if seen.insert(url.clone()) {
                entries.push(Entry {
                    url,
                    hoster: hoster.info().id.to_string(),
                    name,
                    size,
                    online: None,
                });
            }
        }

        if package_name.is_none_or(|n| n.trim().is_empty())
            && entries.iter().any(|en| en.name.is_none())
        {
            let links = entries
                .iter()
                .map(|en| (en.hoster.clone(), en.url.clone()))
                .collect();
            let mut results = pin!(check_links(e, links));
            while let Some((i, info)) = results.next().await {
                if let Some(info) = info {
                    let en = &mut entries[i];
                    en.name = info.name.or(en.name.take());
                    en.size = info.size.or(en.size);
                    en.online = info.online;
                }
            }
        }
        (entries, rejected)
    }

    async fn create(
        &self,
        groups: Vec<(String, Vec<Entry>)>,
        password: Option<&str>,
        autostart: Option<bool>,
        (extract, organize): (Option<bool>, Option<bool>),
        source: &str,
    ) -> Result<Vec<PackageView>, EngineError> {
        let e = &self.inner;
        let staged = self.staged(autostart);
        let mut out = Vec::new();
        for (name, mut entries) in groups {
            let dir_names = e.dir_names.lock().await;
            let dir_name = self.unique_dir_name(&http::sanitize(&name)).await?;
            // Downloads run in this order: by name, so an archive's parts come together and
            // each archive can be extracted (and organized) while the rest still downloads.
            entries.sort_by_cached_key(|en| natural_key(&file_name(en, 0)));
            let files: Vec<db::NewFile> = entries
                .into_iter()
                .enumerate()
                .map(|(i, en)| db::NewFile {
                    id: crate::new_id(),
                    name: file_name(&en, i),
                    url: en.url,
                    hoster: en.hoster,
                    size: en.size.map(|s| s as i64),
                    online: en.online,
                })
                .collect();
            // Marked before the insert: once stored, the scheduler may pick a file up, and one
            // whose link check is pending must not start.
            let unchecked: Vec<String> = files
                .iter()
                .filter(|f| f.online.is_none())
                .map(|f| f.id.clone())
                .collect();
            e.checking.lock().unwrap().extend(unchecked.iter().cloned());
            let stored = async {
                let id =
                    db::create_package(&e.db, &name, &dir_name, password, staged, &files).await?;
                if extract.is_some() {
                    db::set_package_extract(&e.db, &id, extract).await?;
                }
                if organize.is_some() {
                    db::set_package_organize(&e.db, &id, organize).await?;
                }
                self.package(&id).await
            }
            .await;
            drop(dir_names);
            let package = match stored {
                Ok(package) => package,
                Err(err) => {
                    let mut checking = e.checking.lock().unwrap();
                    unchecked.iter().for_each(|id| {
                        checking.remove(id);
                    });
                    return Err(err);
                }
            };
            e.log(
                Some(&package.id),
                LogLevel::Info,
                &added(&package, source, staged),
            )
            .await;
            e.emit_package(&package.id).await;
            self.check_in_background(
                package
                    .files
                    .iter()
                    .filter(|f| f.online.is_none())
                    .map(|f| (f.id.clone(), f.hoster.clone(), f.url.clone()))
                    .collect(),
            );
            crate::engine::hooks::fire(e, "links_added", Some(&package), &[]);
            if !staged {
                crate::engine::hooks::fire(e, "package_queued", Some(&package), &[]);
            }
            out.push(package);
        }
        if !staged {
            e.wake();
        }
        Ok(out)
    }

    /// Checks `(file id, hoster, url)` links in the background: clients learn which are being
    /// checked, then get each file as soon as its result is stored.
    pub(crate) fn check_in_background(&self, files: Vec<(String, String, String)>) {
        if files.is_empty() {
            return;
        }
        let e = self.inner.clone();
        let ids: Vec<String> = files.iter().map(|f| f.0.clone()).collect();
        e.checking.lock().unwrap().extend(ids.iter().cloned());
        e.bus.send(Event::LinksChecking { ids });
        tokio::spawn(async move {
            let (ids, links): (Vec<_>, Vec<_>) =
                files.into_iter().map(|(id, h, url)| (id, (h, url))).unzip();
            let mut failed = HashSet::new();
            // Packages that lost a link to download.
            let mut lost = HashSet::new();
            let urls: Vec<String> = links.iter().map(|(_, url)| url.clone()).collect();
            let mut results = pin!(check_links(&e, links));
            while let Some((i, info)) = results.next().await {
                if let Some(info) = info {
                    let size = info.size.map(|s| s as i64);
                    // Hoster-supplied: it becomes a path, so it must stay a plain file name.
                    let name = info.name.as_deref().map(http::sanitize);
                    let before = db::get_file(&e.db, &ids[i]).await.ok().flatten();
                    let (id, url) = (&ids[i], &urls[i]);
                    let res =
                        db::set_file_check(&e.db, id, url, name.as_deref(), size, info.online);
                    let stored = res.await.unwrap_or_else(|err| {
                        tracing::warn!(file = %id, "storing link check failed: {err}");
                        false
                    });
                    if stored
                        && info.online == Some(false)
                        && let Some(f) = before
                        && f.status == FileStatus::Queued
                    {
                        lost.insert(f.package_id);
                    }
                } else {
                    failed.insert(ids[i].clone());
                }
                e.checking.lock().unwrap().remove(&ids[i]);
                // Also when nothing was found: clients stop showing it as being checked.
                e.emit_file(&ids[i]).await;
                // It may start now (or again, when found online again).
                e.wake();
            }
            log_checks(&e, &ids, &failed).await;
            for package in lost {
                let _ = e.cmd.send(Cmd::Settled(package));
            }
        });
    }

    /// Hold `Inner::dir_names` until the name is stored, or someone else may pick it too.
    pub(crate) async fn unique_dir_name(&self, base: &str) -> Result<String, EngineError> {
        let e = &self.inner;
        if !guard::is_plain_name(base) {
            return Err(EngineError::Invalid(format!(
                "unusable folder name {base:?}"
            )));
        }
        let extract_dir = e.settings().extract_dir.map(PathBuf::from);
        for i in 1.. {
            let candidate = if i == 1 {
                base.to_string()
            } else {
                format!("{base} ({i})")
            };
            if !db::dir_name_taken(&e.db, &candidate).await?
                && !exists(&e.download_dir().join(&candidate)).await
                && match &extract_dir {
                    Some(d) => !exists(&d.join(&candidate)).await,
                    None => true,
                }
            {
                return Ok(candidate);
            }
        }
        unreachable!()
    }
}

/// Checks `(hoster, url)` links: in calls of the hoster's batch size, CHECK_PARALLEL calls at
/// once, hosters taking turns. Yields each link's index and what was found (None: the check
/// failed or timed out) as soon as its call is done.
fn check_links(
    e: &Inner,
    links: Vec<(String, String)>,
) -> impl Stream<Item = (usize, Option<FileInfo>)> + '_ {
    let mut by_hoster: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, (h, _)) in links.iter().enumerate() {
        by_hoster.entry(h).or_default().push(i);
    }
    let mut calls = Vec::new();
    for (id, idx) in by_hoster {
        let hoster = e.registry.hoster(id);
        let batch = hoster.as_ref().map_or(1, |h| h.check_batch().max(1));
        for (turn, chunk) in idx.chunks(batch).enumerate() {
            let urls: Vec<String> = chunk.iter().map(|&i| links[i].1.clone()).collect();
            calls.push((turn, hoster.clone(), chunk.to_vec(), urls));
        }
    }
    // Stable: within a turn, the hosters keep their order.
    calls.sort_by_key(|c| c.0);
    stream::iter(calls)
        .map(move |(_, hoster, idx, urls)| async move {
            let results = match hoster {
                Some(h) => tokio::time::timeout(CHECK_TIMEOUT, h.check(&e.ctx, &urls))
                    .await
                    .unwrap_or_else(|_| {
                        tracing::debug!(?urls, "link check timed out");
                        Vec::new()
                    }),
                None => Vec::new(),
            };
            let mut results = results.into_iter();
            idx.into_iter()
                .zip(urls)
                .map(|(i, url)| match results.next() {
                    Some(Ok(info)) => (i, Some(info)),
                    Some(Err(err)) => {
                        tracing::debug!(%url, "link check failed: {err}");
                        (i, None)
                    }
                    None => (i, None),
                })
                .collect::<Vec<_>>()
        })
        .buffer_unordered(CHECK_PARALLEL)
        .flat_map(stream::iter)
}

/// "added 4 link(s) (ddownload), 3.2 GiB; waiting for review"
fn added(p: &PackageView, source: &str, staged: bool) -> String {
    let hosters: std::collections::BTreeSet<&str> =
        p.files.iter().map(|f| f.hoster.as_str()).collect();
    let size: i64 = p.files.iter().filter_map(|f| f.size).sum();
    let size = match size {
        0 => String::new(),
        n => format!(", {}", crate::engine::human::bytes(n as u64)),
    };
    let next = if staged {
        "waiting for review"
    } else {
        "queued"
    };
    format!(
        "added {} link(s){source} ({}){size}; {next}",
        p.files.len(),
        hosters.into_iter().collect::<Vec<_>>().join(", ")
    )
}

/// How an intake ended, in the log: rejected links are easy to miss in the UI.
async fn log_intake(e: &Inner, label: &str, res: &Result<IntakeResult, EngineError>) {
    let r = match res {
        Ok(r) => r,
        Err(err) => {
            let msg = format!("adding {label} failed: {err}");
            return e.log(None, LogLevel::Error, &msg).await;
        }
    };
    let names: Vec<&str> = r.packages.iter().map(|p| p.name.as_str()).collect();
    let mut msg = format!("added {label}: {} package(s)", names.len());
    if !names.is_empty() {
        msg.push_str(&format!(" ({})", names.join(", ")));
    }
    if r.rejected.is_empty() {
        return e.log(None, LogLevel::Info, &msg).await;
    }
    msg.push_str(&format!("; {} rejected:", r.rejected.len()));
    for x in &r.rejected {
        msg.push_str(&format!("\n{}: {}", x.url, x.reason));
    }
    e.log(None, LogLevel::Warn, &msg).await;
}

/// One entry per package once its links are checked: offline links name themselves.
async fn log_checks(e: &Inner, ids: &[String], failed: &HashSet<String>) {
    let mut by_package: HashMap<String, Vec<crate::model::FileView>> = HashMap::new();
    for id in ids {
        if let Ok(Some(f)) = db::get_file(&e.db, id).await {
            by_package.entry(f.package_id.clone()).or_default().push(f);
        }
    }
    for (package, files) in by_package {
        let online = files.iter().filter(|f| f.online == Some(true)).count();
        let offline: Vec<&str> = files
            .iter()
            .filter(|f| f.online == Some(false))
            .map(|f| f.name.as_str())
            .collect();
        let unknown = files.iter().filter(|f| failed.contains(&f.id)).count();
        let mut msg = format!("link check: {online} online");
        if unknown > 0 {
            msg.push_str(&format!(", {unknown} could not be checked"));
        }
        let level = if offline.is_empty() {
            LogLevel::Info
        } else {
            msg.push_str(&format!(
                ", {} offline: {}",
                offline.len(),
                offline.join(", ")
            ));
            LogLevel::Warn
        };
        e.log(Some(&package), level, &msg).await;
    }
}

fn file_name(en: &Entry, i: usize) -> String {
    let raw = en
        .name
        .clone()
        .or_else(|| http::url_filename(&en.url))
        .unwrap_or_else(|| format!("file-{}", i + 1));
    http::sanitize(&raw)
}

/// Sort key for natural order: `e2` before `e10`, case ignored.
fn natural_key(name: &str) -> Vec<(String, u64)> {
    let mut key = Vec::new();
    let mut text = String::new();
    let lower = name.to_lowercase();
    let mut chars = lower.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            let mut n = c.to_digit(10).unwrap_or(0) as u64;
            while let Some(d) = chars.peek().and_then(|d| d.to_digit(10)) {
                n = n.saturating_mul(10).saturating_add(d as u64);
                chars.next();
            }
            key.push((std::mem::take(&mut text), n));
        } else {
            text.push(c);
        }
    }
    key.push((text, 0));
    key
}

/// Groups entries into packages, keeping the order in which groups first appear.
fn group(entries: Vec<Entry>, name: Option<&str>) -> Vec<(String, Vec<Entry>)> {
    if entries.is_empty() {
        return Vec::new();
    }
    if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) {
        return vec![(n.to_string(), entries)];
    }
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, (String, Vec<Entry>)> = HashMap::new();
    for (i, en) in entries.into_iter().enumerate() {
        let display = package_name_from(&file_name(&en, i));
        let key = display.to_lowercase();
        if !groups.contains_key(&key) {
            order.push(key.clone());
        }
        groups
            .entry(key)
            .or_insert_with(|| (display, Vec::new()))
            .1
            .push(en);
    }
    order
        .into_iter()
        .filter_map(|k| groups.remove(&k))
        .collect()
}

/// "Show.S01.part1.rar" -> "Show.S01", "backup.7z.001" -> "backup", "a.r01" -> "a".
pub(crate) fn package_name_from(file: &str) -> String {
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

    #[test]
    fn natural_order_keeps_archive_parts_together() {
        let mut names = vec![
            "Show.E10.part1.rar",
            "Show.E02.part2.rar",
            "show.e2.part10.rar",
            "Show.E02.part1.rar",
            "Show.E10.part2.rar",
            "show.e2.part9.rar",
        ];
        names.sort_by_cached_key(|n| super::natural_key(n));
        assert_eq!(
            names,
            [
                "Show.E02.part1.rar",
                "Show.E02.part2.rar",
                "show.e2.part9.rar",
                "show.e2.part10.rar",
                "Show.E10.part1.rar",
                "Show.E10.part2.rar",
            ]
        );
    }
    use super::*;

    #[test]
    fn package_names() {
        assert_eq!(package_name_from("Show.S01.part1.rar"), "Show.S01");
        assert_eq!(package_name_from("backup.7z.001"), "backup");
        assert_eq!(package_name_from("movie.mkv"), "movie");
        assert_eq!(package_name_from("noext"), "noext");
        assert_eq!(package_name_from("Linux-ISO-2026.7z.002"), "Linux-ISO-2026");
        assert_eq!(package_name_from("archive.r01"), "archive");
    }

    #[test]
    fn extracts_urls_from_text() {
        let text = "Part 1: https://rapidgator.net/file/a/x.part1.rar\nmirror (https://1fichier.com/?abc).\nhttps://rapidgator.net/file/a/x.part1.rar";
        assert_eq!(
            extract_urls(text),
            [
                "https://rapidgator.net/file/a/x.part1.rar",
                "https://1fichier.com/?abc"
            ]
        );
    }

    fn entry(name: &str) -> Entry {
        Entry {
            url: format!("https://h/{name}"),
            hoster: "h".into(),
            name: Some(name.into()),
            size: None,
            online: None,
        }
    }

    #[test]
    fn groups_archive_sets() {
        let g = group(
            vec![
                entry("Show.part1.rar"),
                entry("Other.zip"),
                entry("show.part2.rar"),
            ],
            None,
        );
        assert_eq!(
            g.iter()
                .map(|(n, e)| (n.as_str(), e.len()))
                .collect::<Vec<_>>(),
            [("Show", 2), ("Other", 1)]
        );
        let g = group(vec![entry("a.rar"), entry("b.rar")], Some("Mine"));
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].0, "Mine");
    }
}
