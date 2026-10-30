use reqwest::StatusCode;

/// Classified download errors; the scheduler picks the reaction from the class.
#[derive(Debug, thiserror::Error)]
pub enum DlError {
    /// Network trouble, 5xx, 429, truncated body. Retried with backoff.
    #[error("temporary: {0}")]
    Temporary(String),
    /// The hoster asked us to wait (free-mode timers, limits). Doesn't count as a retry.
    #[error("waiting: {reason}")]
    Wait { secs: u64, reason: String },
    /// 404/410: the file is gone. Not retried.
    #[error("file offline ({0})")]
    Offline(StatusCode),
    /// Anything retrying won't fix (other 4xx, local disk errors, bad data).
    #[error("{0}")]
    Fatal(String),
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
            None => Self::Temporary(e.to_string()),
        }
    }
}

impl From<std::io::Error> for DlError {
    fn from(e: std::io::Error) -> Self {
        Self::Fatal(format!("disk: {e}"))
    }
}

impl From<sqlx::Error> for DlError {
    fn from(e: sqlx::Error) -> Self {
        Self::Fatal(format!("database: {e}"))
    }
}
