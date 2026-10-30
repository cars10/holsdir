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
    /// Retries for temporary errors before a file fails.
    pub max_retries: u32,
    /// How often live progress is pushed to clients.
    pub progress_interval_ms: u64,
    /// Confirm added links right away instead of staging them for review.
    pub auto_confirm: bool,
    /// Accept plain http(s) links from hosts without a plugin.
    pub direct_http: bool,
    /// Per-hoster limits, keyed by hoster id. They apply inside the global limits.
    pub hosters: BTreeMap<String, HosterLimits>,
}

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
            progress_interval_ms: 1000,
            auto_confirm: false,
            direct_http: false,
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
        if self.max_retries > 100 {
            return Err("max_retries must be at most 100".into());
        }
        Ok(())
    }

    pub fn hoster(&self, id: &str) -> HosterLimits {
        self.hosters.get(id).cloned().unwrap_or_default()
    }
}
