//! Actions on single links of a running (confirmed, unfinished) package: pause, resume,
//! redownload, remove. Staged packages are edited in `edit.rs`.

use crate::db::{archives, packages as db};
use crate::model::{ArchiveStatus, FileStatus, FileView, PackageView};

use super::{Cmd, Engine, EngineError, Inner, guard};

#[derive(Debug, Clone, Copy)]
pub(crate) enum LinkAction {
    Pause,
    Resume,
    Redownload,
    Remove,
}

impl Engine {
    pub async fn pause_link(&self, id: &str) -> Result<(), EngineError> {
        self.link_action(id, LinkAction::Pause).await
    }

    /// Queues a paused or failed link again with a fresh retry budget.
    pub async fn resume_link(&self, id: &str) -> Result<(), EngineError> {
        self.link_action(id, LinkAction::Resume).await
    }

    /// Deletes what was downloaded of the link and downloads it again from scratch.
    pub async fn redownload_link(&self, id: &str) -> Result<(), EngineError> {
        self.link_action(id, LinkAction::Redownload).await
    }

    /// Removes the link and its partial or downloaded file. A package left without links
    /// goes away.
    pub async fn remove_link(&self, id: &str) -> Result<(), EngineError> {
        self.link_action(id, LinkAction::Remove).await
    }

    async fn link_action(&self, id: &str, action: LinkAction) -> Result<(), EngineError> {
        let f = db::get_file(&self.inner.db, id)
            .await?
            .ok_or(EngineError::NotFound)?;
        let p = self.package(&f.package_id).await?;
        if p.staged {
            return Err(EngineError::Invalid("package is not confirmed yet".into()));
        }
        // shortcut: a finished package may be extracted and
        // organized already; single links there would need un-finishing it. Use the package's
        // Redownload until someone needs more.
        if p.finished_at.is_some() {
            return Err(EngineError::Invalid(
                "package is finished; redownload the whole package instead".into(),
            ));
        }
        self.request(|reply| Cmd::Link {
            id: id.to_string(),
            action,
            reply,
        })
        .await?
    }
}

/// The package's archive sets that have `name` as one of their parts, as they are now.
async fn sets_with(
    e: &Inner,
    package_id: &str,
    name: &str,
) -> sqlx::Result<Vec<crate::model::ArchiveView>> {
    let mut out = Vec::new();
    for a in archives::for_package(&e.db, package_id).await? {
        if archives::parts(&e.db, &a.id)
            .await?
            .iter()
            .any(|x| x == name)
        {
            out.push(a);
        }
    }
    Ok(out)
}

/// Before a file is deleted (redownload, remove), in the scheduler: its sets that aren't
/// extracted yet are forgotten, each in one step the extraction worker can't get between (they
/// are found again once the file is back). Refused while one of them extracts.
pub(crate) async fn release_sets(e: &Inner, f: &FileView) -> Result<(), EngineError> {
    for a in sets_with(e, &f.package_id, &f.name).await? {
        archives::forget(&e.db, &a.id).await?;
    }
    if sets_with(e, &f.package_id, &f.name).await?.iter().any(|a| {
        matches!(
            a.status,
            ArchiveStatus::Extracting | ArchiveStatus::Organizing
        )
    }) {
        return Err(EngineError::Invalid(
            "wait for the extraction to finish".into(),
        ));
    }
    Ok(())
}

/// Runs in the scheduler, after `release_sets` and after the link's transfer (if any) was
/// stopped. A package left without links is the scheduler's to remove.
pub(crate) async fn apply(e: &Inner, f: &FileView, action: LinkAction) -> Result<(), EngineError> {
    let p = db::get_package(&e.db, &f.package_id)
        .await?
        .ok_or(EngineError::NotFound)?;
    match action {
        LinkAction::Pause => {
            if matches!(
                f.status,
                FileStatus::Queued | FileStatus::Waiting | FileStatus::Downloading
            ) {
                db::reset_file_status(&e.db, &f.id, FileStatus::Paused).await?;
            }
            e.emit_file(&f.id).await;
        }
        LinkAction::Resume => {
            if matches!(f.status, FileStatus::Paused | FileStatus::Failed) {
                db::reset_file_status(&e.db, &f.id, FileStatus::Queued).await?;
            }
            e.emit_file(&f.id).await;
        }
        LinkAction::Redownload => {
            delete_on_disk(e, &p, f).await;
            db::reset_file(&e.db, &f.id, FileStatus::Queued).await?;
            e.emit_package(&p.id).await;
        }
        LinkAction::Remove => {
            delete_on_disk(e, &p, f).await;
            db::delete_files(&e.db, std::slice::from_ref(&f.id)).await?;
            let Some(p) = db::get_package(&e.db, &p.id).await? else {
                return Ok(());
            };
            if p.files.is_empty() {
                return Ok(());
            }
            e.emit_package(&p.id).await;
            // The removed link may have been the last one the package waited for.
            super::extract::register_sets(e, &p).await;
            super::package::finish_if_complete(e, &p.id).await;
        }
    }
    Ok(())
}

/// The file and its `.part` in the package folder; the package is unfinished, so it's there.
async fn delete_on_disk(e: &Inner, p: &PackageView, f: &FileView) {
    if !guard::is_plain_name(&f.name) {
        tracing::error!(file = f.id, "refusing to delete {:?}", f.name);
        return;
    }
    let dir = e.download_dir().join(&p.dir_name);
    for path in [dir.join(&f.name), dir.join(format!("{}.part", f.name))] {
        if let Err(err) = e.remove_package_file(p, &path).await {
            tracing::warn!("removing {}: {err}", path.display());
        }
    }
}
