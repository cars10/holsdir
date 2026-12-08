//! Editing staged packages before they start: remove links, move links between packages
//! (split, merge), rename. Only staged packages: nothing of theirs is on disk yet, so these
//! are pure database changes.

use std::collections::BTreeSet;

use crate::db::packages as db;
use crate::events::Event;
use crate::model::{FileStatus, LogLevel, PackageView};

use super::{Engine, EngineError, http};

fn started() -> EngineError {
    EngineError::Invalid("links can only be changed before the package starts".into())
}

impl Engine {
    /// The packages the given files belong to; all must be staged.
    async fn staged_sources(&self, ids: &[String]) -> Result<BTreeSet<String>, EngineError> {
        let found = db::file_packages(&self.inner.db, ids).await?;
        if found.len() != ids.len() {
            return Err(EngineError::NotFound);
        }
        let packages: BTreeSet<String> = found.into_iter().map(|(_, p)| p).collect();
        for id in &packages {
            if !self.package(id).await?.staged {
                return Err(started());
            }
        }
        Ok(packages)
    }

    /// Sends each package's new state, or its removal once it has no links left.
    async fn settle(&self, ids: impl IntoIterator<Item = &String>) -> Result<(), EngineError> {
        for id in ids {
            let p = self.package(id).await?;
            if p.files.is_empty() {
                // Before the rows go, so the entry still finds the package's name.
                self.inner
                    .log(Some(id), LogLevel::Info, "removed: no links left")
                    .await;
                if db::delete_empty_package(&self.inner.db, id).await? {
                    self.inner
                        .emit_removed(Event::PackageRemoved { id: id.clone() })
                        .await;
                    continue;
                }
            }
            self.inner.emit_package(id).await;
        }
        Ok(())
    }

    /// Removes links from staged packages; a package left without links goes away.
    pub async fn remove_files(&self, ids: &[String]) -> Result<(), EngineError> {
        if ids.is_empty() {
            return Ok(());
        }
        let sources = self.staged_sources(ids).await?;
        let removing = self.names_by_package(ids).await?;
        if !db::delete_staged_files(&self.inner.db, ids).await? {
            return Err(started());
        }
        for (package, names) in removing {
            let msg = format!("removed {} link(s): {}", names.len(), names.join(", "));
            self.inner.log(Some(&package), LogLevel::Info, &msg).await;
        }
        self.settle(&sources).await
    }

    /// Moves links into another staged package, or into a new one named `new_name` (which
    /// takes over password and settings from the package of the first link). Emptied packages
    /// go away. Returns the target.
    pub async fn move_files(
        &self,
        ids: &[String],
        target: Option<&str>,
        new_name: Option<&str>,
    ) -> Result<PackageView, EngineError> {
        if ids.is_empty() {
            return Err(EngineError::Invalid("no links given".into()));
        }
        let sources = self.staged_sources(ids).await?;
        let target = match (target, new_name.map(str::trim).filter(|n| !n.is_empty())) {
            (Some(t), _) => {
                if !self.package(t).await?.staged {
                    return Err(EngineError::Invalid(
                        "links can only be moved into a package that hasn't started".into(),
                    ));
                }
                t.to_string()
            }
            (None, Some(name)) => {
                let first = db::file_packages(&self.inner.db, &ids[..1]).await?;
                let from = self.package(&first[0].1).await?;
                let password = db::package_password(&self.inner.db, &from.id).await?;
                let _dir_names = self.inner.dir_names.lock().await;
                let dir_name = self.unique_dir_name(&http::sanitize(name)).await?;
                let id = db::create_package(
                    &self.inner.db,
                    name,
                    &dir_name,
                    password.as_deref(),
                    true,
                    &[],
                )
                .await?;
                db::set_package_extract(&self.inner.db, &id, from.extract).await?;
                db::set_package_organize(&self.inner.db, &id, from.organize).await?;
                db::set_package_priority(&self.inner.db, &id, from.priority).await?;
                id
            }
            (None, None) => {
                return Err(EngineError::Invalid(
                    "give a target package or a name for a new one".into(),
                ));
            }
        };
        let moving = self.names_by_package(ids).await?;
        if !db::move_files(&self.inner.db, ids, &target).await? {
            // A package just made for them; one with links stays.
            db::delete_empty_package(&self.inner.db, &target).await?;
            return Err(started());
        }
        let to = self.package(&target).await?.name;
        for (package, names) in moving.iter().filter(|(p, _)| *p != target) {
            let from = self.package(package).await?.name;
            let list = names.join(", ");
            let n = names.len();
            let msg = format!("moved {n} link(s) to \"{to}\": {list}");
            self.inner.log(Some(package), LogLevel::Info, &msg).await;
            let msg = format!("got {n} link(s) from \"{from}\": {list}");
            self.inner.log(Some(&target), LogLevel::Info, &msg).await;
        }
        self.inner.emit_package(&target).await;
        let emptied: Vec<String> = sources.into_iter().filter(|s| *s != target).collect();
        self.settle(&emptied).await?;
        self.package(&target).await
    }

    /// Checks the package's links again (online, name, size) in the background; results
    /// arrive as file events. Links found online again are queued again. Done files aren't
    /// checked.
    pub async fn recheck_links(&self, id: &str) -> Result<PackageView, EngineError> {
        let p = self.package(id).await?;
        if p.finished_at.is_some() {
            return Err(EngineError::Invalid("package is finished already".into()));
        }
        let files: Vec<_> = p
            .files
            .iter()
            .filter(|f| f.status != FileStatus::Done)
            .map(|f| (f.id.clone(), f.hoster.clone(), f.url.clone()))
            .collect();
        if !files.is_empty() {
            let msg = format!("checking {} link(s) again", files.len());
            self.inner.log(Some(id), LogLevel::Info, &msg).await;
        }
        self.check_in_background(files);
        Ok(p)
    }

    /// The files' names per package, packages in a stable order.
    async fn names_by_package(
        &self,
        ids: &[String],
    ) -> Result<Vec<(String, Vec<String>)>, EngineError> {
        let mut out: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for id in ids {
            if let Some(f) = db::get_file(&self.inner.db, id).await? {
                out.entry(f.package_id).or_default().push(f.name);
            }
        }
        Ok(out.into_iter().collect())
    }
}
