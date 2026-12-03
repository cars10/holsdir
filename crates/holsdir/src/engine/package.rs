//! Package-level transitions: a file settled, downloads done, package finished.

use crate::db::packages as db;
use crate::model::{ArchiveStatus, FileStatus, LogLevel};

use crate::engine::{Inner, extract, hooks, organize};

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

/// Finishes the package once downloads are done and every archive is extracted. A failed
/// extraction holds it back, so broken parts can be downloaded again; `finish(.., true)`
/// finishes it anyway.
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
    // The folder is in place since the download started; its name was unique then.
    let dir_name = p.dir_name.clone();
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
        drop_download_dir(e, &p).await;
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

/// Once its archives were extracted into a separate folder and cleaned up, the download folder
/// holds only checksums and the like. Organizing removes it only when it moved something (music
/// isn't), so it goes here, organizing or not; the extracted files stay where they are.
pub(crate) async fn drop_download_dir(e: &Inner, p: &crate::model::PackageView) {
    if p.archives.is_empty()
        || e.settings().extract_cleanup == crate::settings::Cleanup::Keep
    {
        return;
    }
    let Some(dir) = e.own_dir(p) else { return };
    if e.extract_dir(p) == dir || !only_leftovers(&dir).await {
        return;
    }
    match e.remove_package_dir(&dir, p).await {
        Ok(()) => {
            let _ = db::set_folder_removed(&e.db, &p.id).await;
            e.emit_package(&p.id).await;
        }
        Err(err) => tracing::warn!("removing {}: {err}", dir.display()),
    }
}

/// Whether `dir` holds nothing a user would miss: the marker, checksum lists and nfo files.
// shortcut: any subfolder counts as content, even an empty one; walk it if archives in
// subfolders turn out to be common.
async fn only_leftovers(dir: &std::path::Path) -> bool {
    const LEFTOVER: &[&str] = &["sfv", "md5", "sha1", "sha256", "nfo"];
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return false;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let is_file = entry.file_type().await.is_ok_and(|t| t.is_file());
        let ext = path
            .extension()
            .and_then(|x| x.to_str())
            .map(str::to_ascii_lowercase);
        let leftover =
            entry.file_name() == ".holsdir" || ext.is_some_and(|x| LEFTOVER.contains(&x.as_str()));
        if !is_file || !leftover {
            return false;
        }
    }
    true
}
