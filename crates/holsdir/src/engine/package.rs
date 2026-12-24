//! Package-level transitions: a file settled, downloads done, package finished.
//!
//! Everything here runs in the scheduler loop. Other tasks send it a `Cmd`: between a file being
//! done and its archive being registered, a package looks complete to anyone else.

use crate::db::packages as db;
use crate::model::{ArchiveStatus, FileStatus, LogLevel};

use crate::engine::{Inner, extract, hooks, links, organize};

/// Called after a file reached done/offline/failed.
pub(crate) async fn file_settled(e: &Inner, package_id: &str, file_name: &str, ok: bool) {
    let Ok(Some(p)) = db::get_package(&e.db, package_id).await else {
        return;
    };
    if ok {
        hooks::fire(
            e,
            "file_done",
            Some(&p),
            &[("file_name", file_name.to_string())],
        );
        extract::register_sets(e, &p).await;
    }
    downloads_settled(e, package_id).await;
}

/// Reports the package once none of its files is still to download, and finishes it if it's
/// complete.
pub(crate) async fn downloads_settled(e: &Inner, package_id: &str) {
    let Ok(Some(p)) = db::get_package(&e.db, package_id).await else {
        return;
    };
    if p.staged {
        return;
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

/// Finishes the package once every file is downloaded and every archive extracted. A missing
/// file or a failed extraction holds it back, so it can be fixed; `finish(.., true)` finishes it
/// anyway.
pub(crate) async fn finish_if_complete(e: &Inner, package_id: &str) {
    finish(e, package_id, false).await;
}

/// `force`: finish despite missing files and failed or password-blocked archives. Returns whether it finished.
pub(crate) async fn finish(e: &Inner, package_id: &str, force: bool) -> bool {
    let Ok(Some(p)) = db::get_package(&e.db, package_id).await else {
        return false;
    };
    let downloaded = p.files.iter().all(|f| f.status.is_finished())
        && p.files.iter().any(|f| f.status == FileStatus::Done);
    if p.finished_at.is_some() || !downloaded || p.archives.iter().any(|a| a.status.is_active()) {
        return false;
    }
    let blocked = failed_archives(&p);
    let missing: Vec<_> = p
        .files
        .iter()
        .filter(|f| f.status != FileStatus::Done)
        .collect();
    let names: Vec<&str> = missing.iter().map(|f| f.name.as_str()).collect();
    let names = names.join(", ");
    if !force && !(blocked.is_empty() && missing.is_empty()) {
        let mut reasons = Vec::new();
        if !missing.is_empty() {
            reasons.push(format!("files missing: {names}"));
        }
        if !blocked.is_empty() {
            reasons.push(format!("extraction failed: {}", blocked.join(", ")));
        }
        let reason = reasons.join("; ");
        let msg = format!("{reason}; waiting for you to fix it or finish without");
        e.log(Some(package_id), LogLevel::Warn, &msg).await;
        hooks::fire(e, "package_failed", Some(&p), &[("reason", reason)]);
        return false;
    }
    // The folder is in place since the download started; its name was unique then.
    let dir_name = p.dir_name.clone();
    let path = e.download_dir().join(&dir_name).display().to_string();
    match db::set_package_finished(&e.db, &p.id, &dir_name, &path).await {
        Ok(true) => {}
        // A link check or an account that works again just queued one of its files.
        Ok(false) => return false,
        Err(err) => {
            tracing::error!(package = p.id, "{err}");
            return false;
        }
    }
    // Their partial files are as big as the whole file, and of no use anymore.
    for f in &missing {
        links::delete_part(e, &p, f).await;
    }
    if !missing.is_empty() {
        let msg = format!("finishing without {names}");
        e.log(Some(package_id), LogLevel::Warn, &msg).await;
    }
    e.emit_package(&p.id).await;
    let Ok(Some(p)) = db::get_package(&e.db, package_id).await else {
        return true;
    };
    let failed = failed_archives(&p);
    if failed.is_empty() {
        let mut msg = format!("finished: {path}");
        if let Some(x) = p.extract_path.as_ref().filter(|x| **x != path) {
            msg.push_str(&format!("; extracted to {x}"));
        }
        e.log(Some(package_id), LogLevel::Info, &msg).await;
        hooks::fire(e, "package_finished", Some(&p), &[]);
        organize::queue(e, &p).await;
        drop_download_dir(e, &p).await;
    } else {
        // Finished without extracting: package_failed already fired when extraction failed.
        e.log(
            Some(package_id),
            LogLevel::Warn,
            &format!("finished without extracting {}: {path}", failed.join(", ")),
        )
        .await;
    }
    true
}

/// An extraction ended. One retried on a finished package can complete it now.
pub(crate) async fn extracted(e: &Inner, package_id: &str) {
    let Ok(Some(p)) = db::get_package(&e.db, package_id).await else {
        return;
    };
    if p.finished_at.is_none() {
        // A part may have come while the set was tried without it.
        extract::register_sets(e, &p).await;
        finish_if_complete(e, package_id).await;
    } else if p.archives.iter().all(|a| a.status == ArchiveStatus::Done) {
        hooks::fire(e, "package_finished", Some(&p), &[]);
        organize::queue(e, &p).await;
        drop_download_dir(e, &p).await;
    }
    // An organize run may have waited for this extraction.
    e.organize.notify.notify_one();
    e.emit_package(package_id).await;
}

/// At startup: finishes packages that were complete when holsdir stopped before it got to that.
pub(crate) async fn recover(e: &Inner) {
    for p in db::list_packages(&e.db).await.unwrap_or_default() {
        if p.staged
            || p.finished_at.is_some()
            || p.files.is_empty()
            || p.files.iter().any(|f| f.status != FileStatus::Done)
            || !failed_archives(&p).is_empty()
        {
            continue;
        }
        extract::register_sets(e, &p).await;
        finish_if_complete(e, &p.id).await;
    }
}

pub(crate) fn failed_archives(p: &crate::model::PackageView) -> Vec<String> {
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
    if p.archives.is_empty() || e.settings().extract_cleanup == crate::settings::Cleanup::Keep {
        return;
    }
    let Some(dir) = e.own_dir(p) else { return };
    if e.extract_dir(p) == dir || !only_leftovers(&dir).await {
        return;
    }
    let (level, msg) = match e.remove_package_dir(&dir, p).await {
        Ok(()) => {
            let _ = db::set_folder_removed(&e.db, &p.id).await;
            e.emit_package(&p.id).await;
            let msg = format!("deleted {}: only leftovers after extracting", dir.display());
            (LogLevel::Info, msg)
        }
        Err(err) => (
            LogLevel::Warn,
            format!("deleting {} failed: {err}", dir.display()),
        ),
    };
    e.log(Some(&p.id), level, &msg).await;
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
