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
    /// How the last attempt was routed: an account's service id ("1fichier", "ddownload") or "free".
    pub route: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, sqlx::FromRow)]
pub struct PackageView {
    #[schema(format = Uuid)]
    pub id: String,
    pub name: String,
    /// Directory name below the download dir.
    pub dir_name: String,
    /// Archive password tried first when extracting.
    pub password: Option<String>,
    pub priority: i64,
    pub created_at: i64,
    /// Set once every file is done and every archive extracted.
    pub finished_at: Option<i64>,
    /// Waiting in the link grabber for confirmation.
    pub staged: bool,
    /// Extract archives; null = follow the `extract` setting.
    pub extract: Option<bool>,
    /// Organize after finishing; null = follow the `organize` setting.
    pub organize: Option<bool>,
    pub organize_status: Option<OrganizeStatus>,
    /// What organizing did, or why it failed.
    pub organize_note: Option<String>,
    /// Absolute folder the finished download was moved to.
    pub download_path: Option<String>,
    /// The separate extraction folder holsdir created for the package, once it has one.
    pub extract_path: Option<String>,
    /// The package folder was deleted after organizing.
    pub folder_removed: bool,
    /// Files moved by organizing, oldest first.
    #[sqlx(skip)]
    pub moves: Vec<MoveView>,
    #[sqlx(skip)]
    pub files: Vec<FileView>,
    /// Archive sets found in this package and their extraction state.
    #[sqlx(skip)]
    pub archives: Vec<ArchiveView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum OrganizeStatus {
    Pending,
    Running,
    Done,
    /// Done, but some files went to the unsorted folder.
    Partial,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum ArchiveStatus {
    /// Waiting for its parts or for a free extraction slot.
    Pending,
    Extracting,
    /// Extracted; cleaning up and moving its videos into the library.
    Organizing,
    Done,
    Failed,
    /// No known password worked; set one on the package and retry.
    NeedsPassword,
}

impl ArchiveStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Extracting | Self::Organizing)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, sqlx::FromRow)]
pub struct ArchiveView {
    #[schema(format = Uuid)]
    pub id: String,
    #[schema(format = Uuid)]
    pub package_id: String,
    /// First part, relative to the package directory.
    pub first_part: String,
    /// 0 = downloaded archive, 1+ = found inside another archive.
    pub depth: i64,
    pub status: ArchiveStatus,
    pub error: Option<String>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
    /// Folder the archive was extracted into.
    pub extracted_to: Option<String>,
    /// Size and number of the extracted files.
    pub extracted_bytes: Option<i64>,
    pub extracted_files: Option<i64>,
}

/// A file organizing moved into the media library.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, sqlx::FromRow)]
pub struct MoveView {
    #[serde(skip)]
    pub package_id: String,
    pub source: String,
    pub target: String,
    pub size: Option<i64>,
    /// Not recognised; moved with the unsorted template.
    pub unsorted: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    /// Output of a user hook.
    Hook,
}

#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct LogEntry {
    /// Grows with every entry: pass it as `before`/`after` to page.
    pub id: i64,
    pub ts: i64,
    pub level: LogLevel,
    /// Null for entries about holsdir as a whole (settings, accounts, added links).
    #[schema(format = Uuid)]
    pub package_id: Option<String>,
    /// The package's name, kept after it was removed.
    pub package_name: Option<String>,
    pub message: String,
}
