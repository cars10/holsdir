//! Runtime settings: stored in SQLite, editable live through the API.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct Settings {
    /// Global pause: running downloads stop, nothing new starts.
    pub paused: bool,
    pub max_parallel_downloads: u32,
    /// Upper bound for connections per file; hoster plugins may lower it.
    pub max_conns_per_file: u32,
    /// KiB/s across all downloads, 0 = unlimited.
    pub speed_limit_kib: u64,
    /// Retries for server errors (5xx, odd answers) before a file fails. Network errors retry
    /// forever, and an attempt that downloaded something restores the full budget.
    pub max_retries: u32,
    /// How often live progress is pushed to clients.
    pub progress_interval_ms: u64,
    /// Confirm added links right away instead of staging them for review.
    pub auto_confirm: bool,
    /// Absolute path for downloads; None = `/holsdir/downloads`.
    pub download_dir: Option<String>,
    /// Extract archives automatically once all their parts are downloaded.
    pub extract: bool,
    /// Absolute path; archives are extracted to `<extract_dir>/<package dir>`.
    /// None = into the package folder.
    pub extract_dir: Option<String>,
    /// Move finished downloads into the media library (per package overridable).
    pub organize: bool,
    /// Absolute library folders the templates of their kind are relative to.
    pub movies_dir: Option<String>,
    pub series_dir: Option<String>,
    pub unsorted_dir: Option<String>,
    /// Naming templates (see `engine::organize::template`); relative to the folder of their
    /// kind unless they start with `/`. The file extension is appended.
    pub movie_template: String,
    pub series_template: String,
    pub unsorted_template: String,
    /// Language for looked-up names (ISO 639-1); None = from the release name, else English.
    pub organize_language: Option<String>,
    /// TMDB API key (v3 key or v4 read token): movie names and names in any language.
    /// Without one, series are looked up on TVmaze (English) and movies keep the release name.
    pub tmdb_api_key: Option<String>,
    /// What happens to archive parts after a successful extraction.
    pub extract_cleanup: Cleanup,
    /// How deep archives inside archives are extracted (0 = only downloaded ones).
    pub extract_max_depth: u32,
    pub max_parallel_extractions: u32,
    /// Threads per extraction, 0 = all cores. Only 7z (LZMA2) uses more than one; 7-Zip
    /// decodes RAR and zip on one core whatever this says.
    pub extract_threads: u32,
    /// Bytes extracting leaves free on the disk; an extraction that would use them is refused or
    /// stopped.
    pub extract_min_free: u64,
    /// CPU and disk priority of 7-Zip.
    pub extract_priority: Priority,
    /// Shell commands run on events (see examples/hooks).
    pub hooks: Vec<Hook>,
    /// Hook processes are killed after this long.
    pub hook_timeout_secs: u64,
    /// Per-hoster limits, keyed by hoster id. They apply inside the global limits.
    pub hosters: BTreeMap<String, HosterLimits>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Cleanup {
    /// Delete archive parts.
    Delete,
    /// Keep everything.
    Keep,
    /// Move parts to `<download dir>/.trash/<package dir>`.
    Trash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Normal,
    /// Yields to other work: nice 10, lowest best-effort disk priority.
    Low,
    /// Only uses what nothing else needs: nice 19, idle disk class.
    Lowest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Hook {
    /// Event name (e.g. `package_finished`) or `*` for all events.
    pub event: String,
    /// Run with `sh -c`; context in `HOLSDIR_*` env vars and JSON on stdin.
    pub command: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

/// Events hooks can subscribe to.
pub const HOOK_EVENTS: &[&str] = &[
    "links_added",
    "package_queued",
    "download_started",
    "file_done",
    "download_done",
    "extraction_done",
    "extraction_failed",
    "package_finished",
    "package_organized",
    "package_failed",
    "queue_empty",
];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct HosterLimits {
    pub max_parallel: Option<u32>,
    /// KiB/s, 0 or absent = unlimited.
    pub speed_limit_kib: Option<u64>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            paused: false,
            max_parallel_downloads: 3,
            max_conns_per_file: 4,
            speed_limit_kib: 0,
            max_retries: 5,
            progress_interval_ms: 500, // `bar-fill` in style.css is timed to it
            auto_confirm: false,
            extract: true,
            download_dir: None,
            extract_dir: None,
            organize: false,
            // The image creates `/holsdir/media`.
            movies_dir: Some("/holsdir/media/Movies".into()),
            series_dir: Some("/holsdir/media/Series".into()),
            unsorted_dir: Some("/holsdir/media/Unsorted".into()),
            // Release-style file names with the quality, so different versions can sit side by
            // side; empty values leave no trace. Movies have no folder of their own.
            movie_template:
                "{title.dots}.{year}{.resolution}{.hdr}{.source}{.vcodec}{.audio.dots}".into(),
            series_template: concat!(
                "{show}/S{season:02}/",
                "{show.dots}.{sxe}{.episode_title.dots}{.resolution}{.hdr}{.source}{.vcodec}{.audio.dots}"
            )
            .into(),
            unsorted_template: "{filename}".into(),
            organize_language: None,
            tmdb_api_key: None,
            extract_cleanup: Cleanup::Delete,
            extract_max_depth: 5,
            max_parallel_extractions: 1,
            extract_threads: 0,
            extract_min_free: 2 << 30,
            extract_priority: Priority::Normal,
            hooks: Vec::new(),
            hook_timeout_secs: 600,
            hosters: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=64).contains(&self.max_parallel_downloads) {
            return Err("max_parallel_downloads must be 1-64".into());
        }
        if !(1..=32).contains(&self.max_conns_per_file) {
            return Err("max_conns_per_file must be 1-32".into());
        }
        if !(250..=4000).contains(&self.progress_interval_ms) {
            return Err("progress_interval_ms must be 250-4000".into());
        }
        if !(1..=8).contains(&self.max_parallel_extractions) {
            return Err("max_parallel_extractions must be 1-8".into());
        }
        if self.extract_threads > 64 {
            return Err("extract_threads must be at most 64".into());
        }
        if self.extract_max_depth > 10 {
            return Err("extract_max_depth must be at most 10".into());
        }
        if !(1..=86400).contains(&self.hook_timeout_secs) {
            return Err("hook_timeout_secs must be 1-86400".into());
        }
        for h in &self.hooks {
            if h.event != "*" && !HOOK_EVENTS.contains(&h.event.as_str()) {
                return Err(format!("unknown hook event: {}", h.event));
            }
            if h.command.trim().is_empty() {
                return Err("hook command must not be empty".into());
            }
        }
        if let Some(d) = &self.download_dir
            && !std::path::Path::new(d).is_absolute()
        {
            return Err("download_dir must be an absolute path".into());
        }
        if let Some(d) = &self.extract_dir
            && !std::path::Path::new(d).is_absolute()
        {
            return Err("extract_dir must be an absolute path".into());
        }
        for (name, dir, template) in self.libraries() {
            if let Some(d) = dir
                && !std::path::Path::new(d).is_absolute()
            {
                return Err(format!("{name}_dir must be an absolute path"));
            }
            crate::engine::organize::template::validate(template)
                .map_err(|e| format!("{name} template: {e}"))?;
            if self.organize && dir.is_none() && !template.starts_with('/') {
                return Err(format!(
                    "organizing needs a {name}_dir, or a {name} template starting with /"
                ));
            }
        }
        if let Some(l) = &self.organize_language
            && !(l.len() == 2 && l.chars().all(|c| c.is_ascii_lowercase()))
        {
            return Err("organize_language must be a two-letter code like \"de\"".into());
        }
        if self.max_retries > 100 {
            return Err("max_retries must be at most 100".into());
        }
        Ok(())
    }

    /// Name, folder and template of each library: movies, series, unsorted.
    pub fn libraries(&self) -> [(&'static str, Option<&str>, &str); 3] {
        [
            ("movies", self.movies_dir.as_deref(), &self.movie_template),
            ("series", self.series_dir.as_deref(), &self.series_template),
            (
                "unsorted",
                self.unsorted_dir.as_deref(),
                &self.unsorted_template,
            ),
        ]
    }

    pub fn hoster(&self, id: &str) -> HosterLimits {
        self.hosters.get(id).cloned().unwrap_or_default()
    }
}
