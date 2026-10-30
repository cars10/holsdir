//! Domain types shared by the database, engine and API.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Lifecycle of a single file. Stored as lowercase text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum FileStatus {
    Queued,
    Downloading,
    /// Backoff or hoster wait; `retry_at` says when it's eligible again.
    Waiting,
    Paused,
    Done,
    /// Gone from the hoster (404/410). Not retried.
    Offline,
    /// Gave up after retries or hit a non-retryable error.
    Failed,
}

impl FileStatus {
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Done | Self::Offline | Self::Failed)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, sqlx::FromRow)]
pub struct FileView {
    #[schema(format = Uuid)]
    pub id: String,
    #[schema(format = Uuid)]
    pub package_id: String,
    pub url: String,
    pub hoster: String,
    pub name: String,
    /// Total size in bytes, once known.
    pub size: Option<i64>,
    pub bytes_done: i64,
    pub status: FileStatus,
    /// False when the server doesn't support range requests; a restart begins from zero.
    pub resumable: bool,
    pub retries: i64,
    /// Unix seconds; set while `waiting`.
    pub retry_at: Option<i64>,
    pub error: Option<String>,
    /// Link check result; null = not checked (yet).
    pub online: Option<bool>,
    /// How the last attempt was routed: an account's service id ("rapidgator", "realdebrid") or "free".
    pub route: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, sqlx::FromRow)]
pub struct PackageView {
    #[schema(format = Uuid)]
    pub id: String,
    pub name: String,
    /// Directory name below the download dir.
    pub dir_name: String,
    pub priority: i64,
    pub created_at: i64,
    /// Set once every file is done and the package was moved out of `.incomplete`.
    pub finished_at: Option<i64>,
    /// Waiting in the link grabber for confirmation.
    pub staged: bool,
    #[sqlx(skip)]
    pub files: Vec<FileView>,
}
