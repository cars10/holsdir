//! Last line of defence for the user's files. Every recursive delete and every move goes
//! through here: holsdir only ever deletes folders it created for a package, and never
//! overwrites a file it finds in its way.

use std::path::{Component, Path, PathBuf};

/// One plain path segment: not empty, not `.`/`..`, no separators. Package folder names and
/// archive part names must be this, or joining them could point anywhere.
pub(crate) fn is_plain_name(s: &str) -> bool {
    !s.trim().is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', '\0'])
}

/// A relative path made of plain segments only (`sub/a.rar` ok; `../a.rar`, `/a.rar` not).
pub(crate) fn is_plain_relative(s: &str) -> bool {
    !s.is_empty()
        && Path::new(s)
            .components()
            .all(|c| matches!(c, Component::Normal(n) if n.to_str().is_some_and(is_plain_name)))
}

/// Whether `dir` may be deleted as the folder of the package whose folder name is `dir_name`:
/// absolute, without `.`/`..`, named exactly `dir_name`, and neither one of the `protected`
/// folders nor above one.
pub(crate) fn may_remove(dir: &Path, dir_name: &str, protected: &[PathBuf]) -> bool {
    let lexically_ok = is_plain_name(dir_name)
        && dir.is_absolute()
        && dir
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
        && dir.file_name().is_some_and(|n| n == dir_name)
        && dir.parent().is_some_and(|p| p.parent().is_some());
    if !lexically_ok {
        return false;
    }
    // Symlinks can make two spellings name the same folder: compare both forms.
    let forms = |p: &Path| {
        let mut v = vec![p.to_path_buf()];
        v.extend(std::fs::canonicalize(p).ok());
        v
    };
    let dirs = forms(dir);
    !protected
        .iter()
        .flat_map(|p| forms(p))
        .any(|p| dirs.iter().any(|d| p.starts_with(d)))
}

/// Marks a folder holsdir created outside the download folder (the extraction folder); holds
/// the package id.
const MARKER: &str = ".holsdir";

/// Creates `dir` for package `id`, or confirms it already is that package's. A folder that
/// existed without being ours is refused: we'd extract into it, organize and delete it later.
pub(crate) async fn claim_dir(dir: &Path, id: &str) -> std::io::Result<()> {
    if let Some(parent) = dir.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    match tokio::fs::create_dir(dir).await {
        Ok(()) => tokio::fs::write(dir.join(MARKER), id).await,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if owns(dir, id).await {
                Ok(())
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "folder already exists and wasn't created by holsdir for this package",
                ))
            }
        }
        Err(e) => Err(e),
    }
}

/// Whether `dir` was created by `claim_dir` for package `id`.
pub(crate) async fn owns(dir: &Path, id: &str) -> bool {
    tokio::fs::read_to_string(dir.join(MARKER))
        .await
        .is_ok_and(|s| s.trim() == id)
}

/// Renames without ever replacing what's at `to` (fails with `AlreadyExists` instead).
pub(crate) async fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || {
        match rustix::fs::renameat_with(
            rustix::fs::CWD,
            &from,
            rustix::fs::CWD,
            &to,
            rustix::fs::RenameFlags::NOREPLACE,
        ) {
            // shortcut: filesystems without RENAME_NOREPLACE (NFS) get check-then-rename, racy
            // only against something writing that exact name at that moment.
            Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS) => {
                if std::fs::symlink_metadata(&to).is_ok() {
                    return Err(std::io::ErrorKind::AlreadyExists.into());
                }
                std::fs::rename(&from, &to)
            }
            r => r.map_err(std::io::Error::from),
        }
    })
    .await?
}

/// Copies into a new file; never truncates an existing one.
pub(crate) async fn copy_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut src = tokio::fs::File::open(from).await?;
    let mut dst = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .await?;
    // From here on `to` is ours: a failed copy removes it again.
    let res = async {
        tokio::io::copy(&mut src, &mut dst).await?;
        dst.sync_all().await
    }
    .await;
    if res.is_err() {
        let _ = tokio::fs::remove_file(to).await;
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn plain_names() {
        for ok in ["Movie", "Movie (2)", "a.b", ".hidden"] {
            assert!(is_plain_name(ok), "{ok}");
        }
        for bad in ["", " ", ".", "..", "a/b", "/", "a\\b", "a\0b"] {
            assert!(!is_plain_name(bad), "{bad:?}");
        }
        assert!(is_plain_relative("a.rar"));
        assert!(is_plain_relative("sub/a.rar"));
        for bad in ["", "../a.rar", "/a.rar", "sub/../../a", "./a", "a\\..\\b"] {
            assert!(!is_plain_relative(bad), "{bad:?}");
        }
    }

    #[test]
    fn package_folder_may_go() {
        let protected = [p("/media/movies"), p("/dl"), p("/dl/.incomplete")];
        assert!(may_remove(&p("/media/movies/Pkg"), "Pkg", &protected));
        assert!(may_remove(&p("/dl/Pkg"), "Pkg", &protected));
        assert!(may_remove(&p("/dl/.incomplete/Pkg"), "Pkg", &protected));
    }

    #[test]
    fn empty_or_odd_names_never_reach_the_parent() {
        let protected = [p("/media/movies"), p("/dl")];
        // `"/media/movies".join("")` is `/media/movies/`: the library itself.
        assert!(!may_remove(&p("/media/movies").join(""), "", &protected));
        assert!(!may_remove(&p("/media/movies/"), "", &protected));
        assert!(!may_remove(&p("/media/movies/.."), "..", &protected));
        assert!(!may_remove(&p("/media/movies/."), ".", &protected));
        assert!(!may_remove(&p("/media/movies/Pkg/.."), "..", &protected));
        #[allow(clippy::join_absolute_paths)] // exactly the trap being tested
        let root = p("/media/movies").join("/");
        assert!(!may_remove(&root, "/", &protected));
        assert!(!may_remove(&p("/"), "", &protected));
        assert!(!may_remove(&p("/media"), "media", &protected));
        assert!(!may_remove(&p("relative/Pkg"), "Pkg", &protected));
    }

    #[test]
    fn protected_folders_and_their_parents_never_go() {
        let protected = [p("/media/movies"), p("/dl")];
        // A package named like the library folder, sitting right above it.
        assert!(!may_remove(&p("/media/movies"), "movies", &protected));
        assert!(!may_remove(&p("/dl"), "dl", &protected));
        // Media folder configured inside a package's folder.
        let inside = [p("/dl/Pkg/library")];
        assert!(!may_remove(&p("/dl/Pkg"), "Pkg", &inside));
        // The folder must carry the package's name.
        assert!(!may_remove(&p("/media/movies/Other"), "Pkg", &protected));
    }

    #[test]
    fn symlinked_spellings_are_caught() {
        let dir = std::env::temp_dir().join(format!("holsdir-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("real/movies")).unwrap();
        std::os::unix::fs::symlink(dir.join("real/movies"), dir.join("Pkg")).unwrap();
        // `Pkg` is the library under another name.
        assert!(!may_remove(
            &dir.join("Pkg"),
            "Pkg",
            &[dir.join("real/movies")]
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn moves_never_replace() {
        let dir = std::env::temp_dir().join(format!("holsdir-guard-mv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a"), "new").unwrap();
        std::fs::write(dir.join("b"), "users").unwrap();
        let err = rename_new(&dir.join("a"), &dir.join("b"))
            .await
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        let err = copy_new(&dir.join("a"), &dir.join("b")).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(dir.join("b")).unwrap(), "users");
        rename_new(&dir.join("a"), &dir.join("c")).await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("c")).unwrap(), "new");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn only_claims_new_folders() {
        let dir = std::env::temp_dir().join(format!("holsdir-guard-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Users Movie")).unwrap();
        // Existing folder of the user: refused, untouched.
        assert!(claim_dir(&dir.join("Users Movie"), "pkg").await.is_err());
        assert!(!dir.join("Users Movie").join(MARKER).exists());
        // New folder: ours, and claiming again is fine; another package can't have it.
        claim_dir(&dir.join("Pkg"), "pkg").await.unwrap();
        claim_dir(&dir.join("Pkg"), "pkg").await.unwrap();
        assert!(owns(&dir.join("Pkg"), "pkg").await);
        assert!(claim_dir(&dir.join("Pkg"), "other").await.is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
