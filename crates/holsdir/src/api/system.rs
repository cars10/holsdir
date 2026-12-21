use axum::Json;
use axum::extract::State;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::api::error::ApiResult;
use crate::api::state::AppState;
use crate::db::accounts::AccountStatus;
use crate::model::{ArchiveStatus, FileStatus, PackageView};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(system))
        .routes(routes!(stats))
}

#[derive(Serialize, ToSchema)]
pub struct SystemInfo {
    pub version: String,
    pub uptime_secs: u64,
    pub webui_enabled: bool,
    /// The 7-Zip binary used for extraction; null if none was found.
    pub extractor: Option<String>,
    /// 7-Zip's version, as it reports it; null if not found or not readable.
    pub extractor_version: Option<String>,
    /// The MediaInfo binary used for quality tags; null if none was found.
    pub mediainfo: Option<String>,
    /// MediaInfo's version, as it reports it; null if not found or not readable.
    pub mediainfo_version: Option<String>,
    /// Where finished downloads go (the setting, or its default).
    pub download_dir: String,
    /// Free space where the database, downloads, extracted files (if set apart) and the media
    /// library go.
    pub disks: Vec<Disk>,
}

#[derive(Serialize, ToSchema)]
pub struct Disk {
    /// "data", "downloads", "extract" or "media".
    pub role: String,
    pub path: String,
    /// Bytes available to holsdir.
    pub free: u64,
    pub total: u64,
    /// holsdir can write there (or create it, if it doesn't exist yet).
    pub writable: bool,
    /// Whether a volume is mounted at or above the folder. False means the files end up in the
    /// container itself and are lost when it is recreated. Null if the mounts can't be read.
    pub mounted: Option<bool>,
}

/// The mount point the path lives on, from /proc/self/mountinfo: the longest one that is the
/// path or a parent of it.
fn mount_point(mountinfo: &str, path: &std::path::Path) -> Option<std::path::PathBuf> {
    mountinfo
        .lines()
        .filter_map(|l| l.split(' ').nth(4))
        .map(|m| std::path::PathBuf::from(unescape_octal(m)))
        .filter(|m| path.starts_with(m))
        .max_by_key(|m| m.components().count())
}

/// mountinfo writes space, tab, newline and backslash as \040 style octal escapes.
fn unescape_octal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        let code = rest
            .get(i + 1..i + 4)
            .and_then(|o| u8::from_str_radix(o, 8).ok());
        match code {
            Some(c) => {
                out.push(c as char);
                rest = &rest[i + 4..];
            }
            None => {
                out.push('\\');
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(unix)]
fn disk(role: &str, path: &std::path::Path, mountinfo: Option<&str>) -> Option<Disk> {
    // Not created yet (the extraction folder is made on first use): the closest existing parent
    // is on the same disk, and decides whether it can be created.
    let existing = path.ancestors().find(|p| p.exists())?;
    let s = rustix::fs::statvfs(existing).ok()?;
    let real = existing.canonicalize().ok()?;
    Some(Disk {
        role: role.into(),
        path: path.display().to_string(),
        free: s.f_bavail * s.f_frsize,
        total: s.f_blocks * s.f_frsize,
        writable: rustix::fs::access(existing, rustix::fs::Access::WRITE_OK).is_ok(),
        mounted: mountinfo
            .map(|m| mount_point(m, &real).is_some_and(|m| m != std::path::Path::new("/"))),
    })
}

#[cfg(not(unix))]
fn disk(_: &str, _: &std::path::Path, _: Option<&str>) -> Option<Disk> {
    None
}

/// Server version and status.
#[utoipa::path(get, path = "/system", tag = "system",
    responses((status = 200, body = SystemInfo)))]
async fn system(State(state): State<AppState>) -> Json<SystemInfo> {
    let settings = state.engine.settings();
    // holsdir always runs in a container, so the root mount is the container's own layer.
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").ok();
    let (extractor_version, mediainfo_version) = state.engine.tool_versions();
    Json(SystemInfo {
        version: crate::VERSION.into(),
        uptime_secs: state.started.elapsed().as_secs(),
        webui_enabled: state.config.webui_enabled,
        extractor: state.engine.extractor(),
        extractor_version,
        mediainfo: state.engine.mediainfo(),
        mediainfo_version,
        download_dir: state.engine.download_dir().display().to_string(),
        disks: [
            Some(("data", state.config.data_dir.clone())),
            Some(("downloads", state.engine.download_dir())),
            settings.extract_dir.map(|d| ("extract", d.into())),
            settings.movies_dir.map(|d| ("movies", d.into())),
            settings.series_dir.map(|d| ("series", d.into())),
            settings.unsorted_dir.map(|d| ("unsorted", d.into())),
        ]
        .into_iter()
        .flatten()
        .filter_map(|(role, path)| disk(role, &path, mountinfo.as_deref()))
        .collect(),
    })
}

/// A summary for dashboards. Counts leave out packages still in the link grabber, except
/// `staged`, and finished packages.
#[derive(Serialize, ToSchema, Default, Debug, PartialEq)]
pub struct Stats {
    /// The whole queue is paused.
    pub paused: bool,
    /// Bytes/s across all downloads.
    pub speed: u64,
    /// Files transferring now.
    pub downloading: u32,
    /// Files waiting for a slot, a retry or a hoster wait time. Paused files don't count.
    pub queued: u32,
    /// Failed or offline files.
    pub failed: u32,
    /// Packages not finished yet.
    pub packages: u32,
    /// Packages in the link grabber, waiting for confirmation.
    pub staged: u32,
    /// Archive sets extracting or waiting to.
    pub extracting: u32,
    /// Bytes still to download, for files whose size is known. Lags up to a few seconds.
    pub bytes_left: u64,
    /// Seconds until `bytes_left` is done at the current speed; null while nothing downloads.
    pub eta_secs: Option<u64>,
    /// Free bytes where downloads go; null if it can't be read.
    pub free: Option<u64>,
    /// Enabled accounts with wrong credentials or expired premium.
    pub accounts_failing: u32,
}

fn count(packages: &[PackageView]) -> Stats {
    let mut s = Stats::default();
    for p in packages.iter().filter(|p| p.finished_at.is_none()) {
        if p.staged {
            s.staged += 1;
            continue;
        }
        s.packages += 1;
        for f in &p.files {
            match f.status {
                FileStatus::Downloading => s.downloading += 1,
                FileStatus::Queued | FileStatus::Waiting => s.queued += 1,
                FileStatus::Failed | FileStatus::Offline => s.failed += 1,
                FileStatus::Paused | FileStatus::Done => {}
            }
            if matches!(
                f.status,
                FileStatus::Downloading | FileStatus::Queued | FileStatus::Waiting
            ) {
                s.bytes_left += f.size.map_or(0, |n| (n - f.bytes_done).max(0) as u64);
            }
        }
        s.extracting += p
            .archives
            .iter()
            .filter(|a| matches!(a.status, ArchiveStatus::Pending | ArchiveStatus::Extracting))
            .count() as u32;
    }
    s
}

/// Download speed, queue and disk space at a glance, for dashboards like homepage.
#[utoipa::path(get, path = "/stats", tag = "system",
    responses((status = 200, body = Stats)))]
async fn stats(State(state): State<AppState>) -> ApiResult<Json<Stats>> {
    let e = &state.engine;
    // shortcut: loads every package with its files per call, fine for a dashboard polling every
    // few seconds; aggregate in SQL if huge histories make it slow.
    let mut s = count(&e.packages().await?);
    s.paused = e.settings().paused;
    s.speed = e.speed();
    s.eta_secs = (s.speed > 0).then(|| s.bytes_left / s.speed);
    s.free = disk("downloads", &e.download_dir(), None).map(|d| d.free);
    s.accounts_failing = e
        .accounts()
        .await?
        .iter()
        .filter(|a| {
            a.enabled && matches!(a.status, AccountStatus::Invalid | AccountStatus::Expired)
        })
        .count() as u32;
    Ok(Json(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const MOUNTINFO: &str = "\
612 540 0:52 / / rw,relatime master:1 - overlay overlay rw,lowerdir=/x
613 612 0:55 / /proc rw,nosuid - proc proc rw
640 612 259:2 /home/u/holsdir/data /holsdir/data rw,relatime - ext4 /dev/nvme0n1p2 rw
641 612 259:2 /srv/my\\040media /holsdir/my\\040media rw - ext4 /dev/nvme0n1p2 rw
642 612 259:2 /srv/dl /holsdir/downloads rw - ext4 /dev/nvme0n1p2 rw";

    fn package(finished: bool, staged: bool, files: &[(&str, Option<i64>, i64)]) -> PackageView {
        let files: Vec<_> = files
            .iter()
            .map(|(status, size, done)| {
                serde_json::json!({"id": "f", "package_id": "p", "url": "u", "hoster": "h",
                    "name": "n", "size": size, "bytes_done": done, "status": status,
                    "resumable": true, "retries": 0})
            })
            .collect();
        serde_json::from_value(serde_json::json!({"id": "p", "name": "p", "dir_name": "p",
            "priority": 0, "created_at": 0, "finished_at": finished.then_some(1), "staged": staged,
            "folder_removed": false, "moves": [], "archives": [], "files": files}))
        .unwrap()
    }

    #[test]
    fn counts_only_active_packages() {
        let s = count(&[
            package(
                false,
                false,
                &[
                    ("downloading", Some(100), 40),
                    ("queued", None, 0),
                    ("waiting", Some(10), 0),
                    ("paused", Some(1000), 0),
                    ("failed", Some(1000), 0),
                    ("done", Some(5), 5),
                ],
            ),
            package(false, true, &[("queued", Some(1000), 0)]),
            package(true, false, &[("offline", Some(1000), 0)]),
        ]);
        assert_eq!(
            s,
            Stats {
                downloading: 1,
                queued: 2,
                failed: 1,
                packages: 1,
                staged: 1,
                bytes_left: 70,
                ..Stats::default()
            }
        );
    }

    #[test]
    fn finds_the_closest_mount() {
        let at = |p: &str| mount_point(MOUNTINFO, Path::new(p)).unwrap();
        assert_eq!(at("/holsdir/data/x"), Path::new("/holsdir/data"));
        assert_eq!(at("/holsdir/downloads"), Path::new("/holsdir/downloads"));
        assert_eq!(
            at("/holsdir/my media/Movies"),
            Path::new("/holsdir/my media")
        );
        // Not a path prefix match: /holsdir/downloads2 is not inside /holsdir/downloads.
        assert_eq!(at("/holsdir/downloads2"), Path::new("/"));
        assert_eq!(at("/holsdir/media"), Path::new("/"));
    }
}
