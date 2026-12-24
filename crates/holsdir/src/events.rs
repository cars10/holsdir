//! Events on the in-process bus. The WebSocket forwards them as JSON; hooks and stats
//! subscribe to the same stream.

use serde::Serialize;
use tokio::sync::broadcast;
use utoipa::ToSchema;

use crate::db::accounts::Account;
use crate::engine::{IntakeView, Rejected};
use crate::model::{ArchiveView, FileView, PackageView};

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Full state; sent on connect and after a client fell behind.
    Snapshot {
        packages: Vec<PackageView>,
        paused: bool,
        accounts: Vec<Account>,
        /// Intakes still collecting links.
        intakes: Vec<IntakeView>,
        /// Percent of the archive sets extracting right now, by set id.
        archive_progress: std::collections::HashMap<String, u8>,
    },
    /// A package was added or changed (priority, finished). Includes its files.
    Package {
        package: PackageView,
    },
    PackageRemoved {
        #[schema(format = Uuid)]
        id: String,
    },
    /// A file's state changed (status, name, size, error...).
    File {
        file: FileView,
    },
    /// These files' links are being checked; a `file` event follows for each when done.
    LinksChecking {
        ids: Vec<String>,
    },
    /// Links are being collected: folders listed, names checked, or a container decrypted.
    Intake {
        intake: IntakeView,
    },
    /// An intake ended. Its packages arrived before as `package` events.
    IntakeDone {
        #[schema(format = Uuid)]
        id: String,
        /// Links that were not added, with the reason.
        rejected: Vec<Rejected>,
        /// Why nothing was added, e.g. the container could not be decrypted.
        error: Option<String>,
    },
    /// An account was added or changed, or a check finished.
    Account {
        account: Account,
    },
    AccountRemoved {
        #[schema(format = Uuid)]
        id: String,
    },
    /// The account's login is being checked; an `account` event follows.
    AccountChecking {
        #[schema(format = Uuid)]
        id: String,
    },
    /// Periodic progress of running files.
    Progress(Progress),
    QueuePaused {
        paused: bool,
    },
    /// An archive set was found or changed state.
    Archive {
        archive: ArchiveView,
    },
    /// Extraction progress of a running archive set.
    ArchiveProgress {
        #[schema(format = Uuid)]
        id: String,
        #[schema(format = Uuid)]
        package_id: String,
        percent: u8,
    },
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Progress {
    /// Bytes/s across all downloads.
    pub total_speed: u64,
    pub files: Vec<FileProgress>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FileProgress {
    #[schema(format = Uuid)]
    pub id: String,
    pub bytes_done: i64,
    /// Bytes/s.
    pub speed: u64,
    pub connections: u32,
    /// Downloaded; being checked against its checksum.
    pub verifying: bool,
    /// Seconds left of the hoster's countdown before the download can start; 0 = none.
    pub countdown: i64,
}

/// Sends never fail: no subscribers simply means nobody is listening.
#[derive(Clone)]
pub struct Bus(broadcast::Sender<Event>);

impl Bus {
    pub fn new() -> Self {
        Self(broadcast::channel(1024).0)
    }

    pub fn send(&self, event: Event) {
        let _ = self.0.send(event);
    }

    pub fn has_listeners(&self) -> bool {
        self.0.receiver_count() > 0
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.0.subscribe()
    }
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}
