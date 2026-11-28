//! Link intake: text/links/DLC in, (staged) packages out.
//!
//! 1. extract URLs, expand folder links with crawlers
//! 2. match each link to a hoster plugin (unknown hosts are rejected)
//! 3. check links per hoster (name, size, online)
//! 4. group into packages by archive set / base name, or use the given package name

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;

use crate::db::packages as db;
use crate::events::Event;
use crate::model::PackageView;
use futures_util::future::join_all;
use regex::Regex;
use serde::Serialize;
use utoipa::ToSchema;

use crate::engine::{Engine, EngineError, exists, http};

static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"https?://[^\s"'<>\[\]]+"#).unwrap());

const CRAWL_TIMEOUT: Duration = Duration::from_secs(60);
const CHECK_TIMEOUT: Duration = Duration::from_secs(45);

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
}

#[derive(Debug, Serialize, ToSchema)]
pub struct IntakeResult {
    pub packages: Vec<PackageView>,
    /// Links that were not added, with the reason.
    pub rejected: Vec<Rejected>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Rejected {
    pub url: String,
    pub reason: String,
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
        let (entries, rejected) = self.collect(urls, intake.password.as_deref()).await;
        let groups = group(entries, intake.name.as_deref());
        let packages = self
            .create(
                groups,
                intake.password.as_deref(),
                intake.autostart,
                (intake.extract, intake.organize),
            )
            .await?;
        Ok(IntakeResult { packages, rejected })
    }

    /// Imports a DLC container: one package per container package.
    pub async fn add_dlc(
        &self,
        content: &str,
        autostart: Option<bool>,
        overrides: (Option<bool>, Option<bool>),
    ) -> Result<IntakeResult, EngineError> {
        let e = &self.inner;
        let dlc = holsdir_hosters::dlc::decrypt(&e.ctx, &e.dlc_service, content)
            .await
            .map_err(|err| EngineError::Invalid(err.to_string()))?;
        let mut result = IntakeResult {
            packages: Vec::new(),
            rejected: Vec::new(),
        };
        for p in dlc {
            let urls = p.files.into_iter().map(|f| f.url).collect();
            let (entries, rejected) = self.collect(urls, None).await;
            result.rejected.extend(rejected);
            let groups = group(entries, p.name.as_deref());
            result
                .packages
                .extend(self.create(groups, None, autostart, overrides).await?);
        }
        Ok(result)
    }

    async fn collect(
        &self,
        urls: Vec<String>,
        password: Option<&str>,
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
            let name = name.or_else(|| http::url_filename(&url));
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

        // Check links, one batch per hoster, all hosters in parallel.
        let mut by_hoster: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, en) in entries.iter().enumerate() {
            by_hoster.entry(en.hoster.clone()).or_default().push(i);
        }
        let checks = by_hoster.into_iter().map(|(id, idx)| {
            let urls: Vec<String> = idx.iter().map(|&i| entries[i].url.clone()).collect();
            let hoster = e.registry.hoster(&id);
            async move {
                let Some(h) = hoster else {
                    return (idx, Vec::new());
                };
                match tokio::time::timeout(CHECK_TIMEOUT, h.check(&e.ctx, &urls)).await {
                    Ok(results) => (idx, results),
                    Err(_) => (idx, Vec::new()),
                }
            }
        });
        for (idx, results) in join_all(checks).await {
            for (i, res) in idx.into_iter().zip(results) {
                match res {
                    Ok(info) => {
                        let en = &mut entries[i];
                        en.name = info.name.or(en.name.take());
                        en.size = info.size.or(en.size);
                        en.online = info.online;
                    }
                    Err(err) => tracing::debug!(url = %entries[i].url, "link check failed: {err}"),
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
    ) -> Result<Vec<PackageView>, EngineError> {
        let e = &self.inner;
        let staged = !autostart.unwrap_or(e.settings().auto_confirm);
        let mut out = Vec::new();
        for (name, mut entries) in groups {
            let dir_name = self.unique_dir_name(&http::sanitize(&name)).await?;
            // Downloads run in this order: by name, so an archive's parts come together and
            // each archive can be extracted (and organized) while the rest still downloads.
            entries.sort_by_cached_key(|en| natural_key(&file_name(en, 0)));
            let files: Vec<db::NewFile> = entries
                .into_iter()
                .enumerate()
                .map(|(i, en)| db::NewFile {
                    name: file_name(&en, i),
                    url: en.url,
                    hoster: en.hoster,
                    size: en.size.map(|s| s as i64),
                    online: en.online,
                })
                .collect();
            let id = db::create_package(&e.db, &name, &dir_name, password, staged, &files).await?;
            if extract.is_some() {
                db::set_package_extract(&e.db, &id, extract).await?;
            }
            if organize.is_some() {
                db::set_package_organize(&e.db, &id, organize).await?;
            }
            let package = self.package(&id).await?;
            e.bus.send(Event::Package {
                package: package.clone(),
            });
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

    pub(crate) async fn unique_dir_name(&self, base: &str) -> Result<String, EngineError> {
        let e = &self.inner;
        for i in 1.. {
            let candidate = if i == 1 {
                base.to_string()
            } else {
                format!("{base} ({i})")
            };
            if !db::dir_name_taken(&e.db, &candidate).await?
                && !exists(&e.download_dir().join(&candidate)).await
                && !exists(&e.incomplete_dir().join(&candidate)).await
            {
                return Ok(candidate);
            }
        }
        unreachable!()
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
