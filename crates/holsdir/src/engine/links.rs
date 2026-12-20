//! Actions on single links of a running (confirmed, unfinished) package: pause, resume,
//! redownload, remove, replace. Staged packages are edited in `edit.rs`, except for replace.

use crate::db::{archives, packages as db};
use crate::model::{ArchiveStatus, FileStatus, FileView, PackageView};

use super::{Cmd, Engine, EngineError, Inner, guard};

#[derive(Debug, Clone)]
pub(crate) enum LinkAction {
    Pause,
    Resume,
    Redownload,
    Remove,
    /// A new URL, e.g. for a dead link, already matched to its hoster.
    Replace {
        hoster: String,
        url: String,
    },
}

impl Engine {
    pub async fn pause_link(&self, id: &str) -> Result<(), EngineError> {
        self.link_action(id, LinkAction::Pause).await
    }

    /// Queues a paused, failed or waiting link again with a fresh retry budget.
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

    /// Gives a link a new URL (e.g. from a mirror), unless it's downloading or done. It then
    /// downloads from scratch; in a staged package it's checked instead.
    pub async fn replace_link(&self, id: &str, url: &str) -> Result<(), EngineError> {
        let invalid = |msg: &str| Err(EngineError::Invalid(msg.into()));
        let url = url.trim();
        if url::Url::parse(url).is_err() || url.contains(char::is_whitespace) {
            return invalid("not a link");
        }
        let registry = &self.inner.registry;
        if registry.crawler_for(url).is_some() {
            return invalid("that's a folder; paste the link of the file itself");
        }
        let Some(hoster) = registry.hoster_for(url) else {
            return invalid("no plugin for this host");
        };
        // Its result would be stored for the new link.
        if self.inner.checking.lock().unwrap().contains(id) {
            return invalid("the link is being checked; wait a moment");
        }
        let (hoster, url) = (hoster.info().id.to_string(), hoster.normalize(url));
        let action = LinkAction::Replace {
            hoster: hoster.clone(),
            url: url.clone(),
        };
        self.link_action(id, action).await?;
        if let Some(f) = db::get_file(&self.inner.db, id).await?
            && self.package(&f.package_id).await?.staged
        {
            self.check_in_background(vec![(f.id, hoster, url)]);
        }
        Ok(())
    }

    async fn link_action(&self, id: &str, action: LinkAction) -> Result<(), EngineError> {
        self.request(|reply| Cmd::Link {
            id: id.to_string(),
            action,
            reply,
        })
        .await?
    }
}

/// Whether the action fits the package as it is now. Runs in the scheduler, which finishes
/// packages, so the answer holds until the action is done.
pub(crate) async fn allowed(
    e: &Inner,
    f: &FileView,
    action: &LinkAction,
) -> Result<(), EngineError> {
    let p = db::get_package(&e.db, &f.package_id)
        .await?
        .ok_or(EngineError::NotFound)?;
    if p.staged && !matches!(action, LinkAction::Replace { .. }) {
        return Err(EngineError::Invalid("package is not confirmed yet".into()));
    }
    // shortcut: a finished package may be extracted and organized already; single links there
    // would need un-finishing it. Use the package's Redownload until someone needs more.
    if p.finished_at.is_some() {
        return Err(EngineError::Invalid(
            "package is finished; redownload the whole package instead".into(),
        ));
    }
    Ok(())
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
pub(crate) async fn apply(e: &Inner, f: &FileView, action: &LinkAction) -> Result<(), EngineError> {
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
            if matches!(
                f.status,
                FileStatus::Paused | FileStatus::Failed | FileStatus::Waiting
            ) {
                // Asked for by hand: let the hoster say whether its limit still holds (the user
                // may have a new IP), instead of going by what it said last time.
                e.router.unblock_free(&f.hoster);
                db::reset_file_status(&e.db, &f.id, FileStatus::Queued).await?;
            }
            e.emit_file(&f.id).await;
        }
        LinkAction::Redownload => {
            delete_on_disk(e, &p, f).await;
            db::reset_file(&e.db, &f.id, FileStatus::Queued).await?;
            e.emit_package(&p.id).await;
        }
        LinkAction::Replace { hoster, url } => {
            delete_part(e, &p, f).await;
            db::replace_link(&e.db, &f.id, hoster, url).await?;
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
            // With others still missing it can't finish, and would report that once per removed link.
            if p.files.iter().all(|f| f.status == FileStatus::Done) {
                super::package::finish_if_complete(e, &p.id).await;
            }
        }
    }
    Ok(())
}

/// What was downloaded so far of an unfinished file. Not the file itself: the name may belong to
/// another link of the package that is done.
pub(crate) async fn delete_part(e: &Inner, p: &PackageView, f: &FileView) {
    if !guard::is_plain_name(&f.name) {
        return;
    }
    let path = e
        .download_dir()
        .join(&p.dir_name)
        .join(format!("{}.part", f.name));
    if let Err(err) = e.remove_package_file(p, &path).await {
        tracing::warn!("removing {}: {err}", path.display());
    }
}

/// The file and its `.part` in the package folder; the package is unfinished, so it's there.
async fn delete_on_disk(e: &Inner, p: &PackageView, f: &FileView) {
    if !guard::is_plain_name(&f.name) {
        tracing::error!(file = f.id, "refusing to delete {:?}", f.name);
        return;
    }
    delete_part(e, p, f).await;
    // The same file from a mirror, already downloaded: the name on disk is that one's.
    if p.files
        .iter()
        .any(|o| o.id != f.id && o.name == f.name && o.status == FileStatus::Done)
    {
        return;
    }
    let path = e.download_dir().join(&p.dir_name).join(&f.name);
    if let Err(err) = e.remove_package_file(p, &path).await {
        tracing::warn!("removing {}: {err}", path.display());
    }
}
