use reqwest::StatusCode;

/// Classified download errors; the scheduler picks the reaction from the class.
#[derive(Debug, thiserror::Error)]
pub enum DlError {
    /// 5xx, 429, unexpected answers. Retried with backoff, up to `max_retries`.
    #[error("temporary: {0}")]
    Temporary(String),
    /// No connection, timeouts, truncated bodies. Retried with backoff until the network is
    /// back: an outage must not fail downloads for good.
    #[error("network: {0}")]
    Network(String),
    /// The download folder can't be written right now (permissions, full, read-only). Retried
    /// like a network outage: one full disk must not fail the whole queue.
    #[error("disk: {0}")]
    Disk(String),
    /// The hoster asked us to wait (free-mode timers, limits). Doesn't count as a retry.
    #[error("waiting: {reason}")]
    Wait { secs: u64, reason: String },
    /// 404/410: the file is gone. Not retried.
    #[error("file offline ({0})")]
    Offline(StatusCode),
    /// Anything retrying won't fix (other 4xx, bad data).
    #[error("{0}")]
    Fatal(String),
    /// The hoster has no usable account and no free mode.
    #[error("{0}")]
    NoAccount(String),
    /// The download doesn't match its checksum. Downloaded again from scratch a few times.
    #[error("corrupt: {0}")]
    Corrupt(String),
    #[error("cancelled")]
    Cancelled,
}

impl DlError {
    pub fn from_status(status: StatusCode) -> Self {
        match status.as_u16() {
            404 | 410 => Self::Offline(status),
            408 | 429 | 500..=599 => Self::Temporary(format!("HTTP {status}")),
            _ => Self::Fatal(format!("HTTP {status}")),
        }
    }
}

impl From<reqwest::Error> for DlError {
    fn from(e: reqwest::Error) -> Self {
        match e.status() {
            Some(s) => Self::from_status(s),
            None if holsdir_hosters::is_network(&e) => Self::Network(e.to_string()),
            None => Self::Temporary(e.to_string()),
        }
    }
}

impl From<std::io::Error> for DlError {
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind::*;
        match e.kind() {
            PermissionDenied
            | StorageFull
            | QuotaExceeded
            | ReadOnlyFilesystem
            | StaleNetworkFileHandle => Self::Disk(e.to_string()),
            _ => Self::Fatal(format!("disk: {e}")),
        }
    }
}

impl From<sqlx::Error> for DlError {
    fn from(e: sqlx::Error) -> Self {
        Self::Fatal(format!("database: {e}"))
    }
}
