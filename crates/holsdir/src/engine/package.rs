//! Package-level transitions: a file settled, downloads done, package finished.

use crate::db::packages as db;
use crate::model::{ArchiveStatus, FileStatus, LogLevel};

use crate::engine::{Inner, exists, extract, hooks, organize};

/// Called after a file reached done/offline/failed.
pub(crate) async fn file_settled(e: &Inner, package_id: &str, file_name: &str, ok: bool) {
    let Ok(Some(p)) = db::get_package(&e.db, package_id).await else {
        return;
    };
    if ok {
        e.log(
            Some(package_id),
            LogLevel::Info,
            &format!("downloaded {file_name}"),
        )
        .await;
        hooks::fire(
            e,
            "file_done",
            Some(&p),
            &[("file_name", file_name.to_string())],
        );
        extract::register_sets(e, &p).await;
    }
    if p.files.iter().all(|f| f.status.is_finished()) {
        if p.files.iter().any(|f| f.status == FileStatus::Done) {
            hooks::fire(e, "download_done", Some(&p), &[]);
        } else {
            e.log(
                Some(package_id),
                LogLevel::Error,
                "no file could be downloaded",
            )
            .await;
            hooks::fire(
                e,
                "package_failed",
                Some(&p),
                &[("reason", "no file could be downloaded".into())],
            );
        }
    }
    finish_if_complete(e, package_id).await;
}

/// Moves the package out of `.incomplete` once downloads are done and no archive is still
/// waiting or extracting. Failed extractions don't hold the files back.
pub(crate) async fn finish_if_complete(e: &Inner, package_id: &str) {
    let Ok(Some(p)) = db::get_package(&e.db, package_id).await else {
        return;
    };
    // Offline links are skipped: the package is complete once everything else is done.
    let downloaded = p
        .files
        .iter()
        .all(|f| matches!(f.status, FileStatus::Done | FileStatus::Offline))
        && p.files.iter().any(|f| f.status == FileStatus::Done);
    if p.finished_at.is_some() || !downloaded || p.archives.iter().any(|a| a.status.is_active()) {
        return;
    }
    let src = e.incomplete_dir().join(&p.dir_name);
    let mut dir_name = p.dir_name.clone();
    let mut i = 1;
    while exists(&e.download_dir().join(&dir_name)).await {
        i += 1;
        dir_name = format!("{} ({i})", p.dir_name);
    }
    if let Err(err) = tokio::fs::rename(&src, e.download_dir().join(&dir_name)).await {
        tracing::error!(package = p.id, "moving {} failed: {err}", src.display());
        e.log(
            Some(package_id),
            LogLevel::Error,
            &format!("moving to {dir_name} failed: {err}"),
        )
        .await;
        return;
    }
    let path = e.download_dir().join(&dir_name).display().to_string();
    if let Err(err) = db::set_package_finished(&e.db, &p.id, &dir_name, &path).await {
        tracing::error!(package = p.id, "{err}");
    }
    tracing::info!(package = p.id, dir = %dir_name, "package finished");
    e.emit_package(&p.id).await;
    let Ok(Some(p)) = db::get_package(&e.db, package_id).await else {
        return;
    };
    let failed: Vec<&str> = p
        .archives
        .iter()
        .filter(|a| {
            matches!(
                a.status,
                ArchiveStatus::Failed | ArchiveStatus::NeedsPassword
            )
        })
        .map(|a| a.first_part.as_str())
        .collect();
    if failed.is_empty() {
        e.log(
            Some(package_id),
            LogLevel::Info,
            &format!("finished → {dir_name}"),
        )
        .await;
        hooks::fire(e, "package_finished", Some(&p), &[]);
        organize::queue(e, &p).await;
    } else {
        let reason = format!("extraction failed: {}", failed.join(", "));
        e.log(
            Some(package_id),
            LogLevel::Warn,
            &format!("moved to {dir_name}; {reason}"),
        )
        .await;
        hooks::fire(e, "package_failed", Some(&p), &[("reason", reason)]);
    }
}
