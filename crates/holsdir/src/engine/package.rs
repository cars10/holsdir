//! Package-level transitions: a file settled, downloads done, package finished.

use crate::db::packages as db;
use crate::model::{ArchiveStatus, FileStatus, LogLevel};

use crate::engine::{Inner, extract, guard, hooks, organize};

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

/// Moves the package out of `.incomplete` once downloads are done and every archive is
/// extracted. A failed extraction keeps it here, so broken parts can be downloaded again;
/// `finish(.., true)` moves it anyway.
pub(crate) async fn finish_if_complete(e: &Inner, package_id: &str) {
    finish(e, package_id, false).await;
}

/// `force`: finish despite failed or password-blocked archives. Returns whether it finished.
pub(crate) async fn finish(e: &Inner, package_id: &str, force: bool) -> bool {
    let Ok(Some(p)) = db::get_package(&e.db, package_id).await else {
        return false;
    };
    // Offline links are skipped: the package is complete once everything else is done.
    let downloaded = p
        .files
        .iter()
        .all(|f| matches!(f.status, FileStatus::Done | FileStatus::Offline))
        && p.files.iter().any(|f| f.status == FileStatus::Done);
    if p.finished_at.is_some() || !downloaded || p.archives.iter().any(|a| a.status.is_active()) {
        return false;
    }
    let blocked = failed_archives(&p);
    if !force && !blocked.is_empty() {
        let reason = format!("extraction failed: {}", blocked.join(", "));
        e.log(
            Some(package_id),
            LogLevel::Warn,
            &format!("{reason}; waiting for a retry, a redownload or finish without extracting"),
        )
        .await;
        hooks::fire(e, "package_failed", Some(&p), &[("reason", reason)]);
        return false;
    }
    let src = e.incomplete_dir().join(&p.dir_name);
    // A name taken on disk or by another package gets " (2)", " (3)", ...: the folder must stay
    // this package's alone, or deleting it later would take someone else's files.
    let mut dir_name = p.dir_name.clone();
    let mut i = 1;
    let res = loop {
        let taken =
            dir_name != p.dir_name && db::dir_name_taken(&e.db, &dir_name).await.unwrap_or(true);
        if !taken {
            match guard::rename_new(&src, &e.download_dir().join(&dir_name)).await {
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                r => break r,
            }
        }
        i += 1;
        if i > 1000 {
            break Err(std::io::Error::other("no free folder name"));
        }
        dir_name = format!("{} ({i})", p.dir_name);
    };
    if let Err(err) = res {
        tracing::error!(package = p.id, "moving {} failed: {err}", src.display());
        e.log(
            Some(package_id),
            LogLevel::Error,
            &format!("moving to {dir_name} failed: {err}"),
        )
        .await;
        return false;
    }
    let path = e.download_dir().join(&dir_name).display().to_string();
    if let Err(err) = db::set_package_finished(&e.db, &p.id, &dir_name, &path).await {
        tracing::error!(package = p.id, "{err}");
    }
    tracing::info!(package = p.id, dir = %dir_name, "package finished");
    e.emit_package(&p.id).await;
    let Ok(Some(p)) = db::get_package(&e.db, package_id).await else {
        return true;
    };
    let failed = failed_archives(&p);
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
        // Finished without extracting: package_failed already fired when extraction failed.
        e.log(
            Some(package_id),
            LogLevel::Warn,
            &format!(
                "finished without extracting {} → {dir_name}",
                failed.join(", ")
            ),
        )
        .await;
    }
    true
}

fn failed_archives(p: &crate::model::PackageView) -> Vec<String> {
    p.archives
        .iter()
        .filter(|a| {
            matches!(
                a.status,
                ArchiveStatus::Failed | ArchiveStatus::NeedsPassword
            )
        })
        .map(|a| a.first_part.clone())
        .collect()
}
