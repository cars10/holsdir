//! Last line of defence for the user's files. Every recursive delete and every move goes
//! through here: holsdir only ever deletes folders it created for a package, and never
//! overwrites a file it finds in its way.

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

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

/// What deletes must stay out of.
pub(crate) struct Fence<'a> {
    /// Folders that hold all packages or the user's things: never deleted, nor anything
    /// above them. Deleting a package folder inside one is fine.
    pub protected: &'a [PathBuf],
    /// The media library: nothing in it is ever deleted.
    pub untouchable: &'a [PathBuf],
}

/// A path as given and, if it exists, with symlinks resolved: two spellings can name the same
/// thing, so checks compare both.
fn forms(p: &Path) -> Vec<PathBuf> {
    let mut v = vec![p.to_path_buf()];
    v.extend(std::fs::canonicalize(p).ok());
    v
}

/// Whether `path` is one of `dirs` or inside one, in any spelling.
fn within(path: &Path, dirs: &[PathBuf]) -> bool {
    let paths = forms(path);
    dirs.iter()
        .flat_map(|d| forms(d))
        .any(|d| paths.iter().any(|p| p.starts_with(&d)))
}

/// Absolute, and only plain segments: no `.`, no `..`.
fn is_clean_absolute(p: &Path) -> bool {
    p.is_absolute()
        && p.components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
}

/// Whether `dir` may be deleted as the folder of the package whose folder name is `dir_name`:
/// clean and absolute, named exactly `dir_name`, neither a protected folder nor above one, and
/// not in the media library.
pub(crate) fn may_remove(dir: &Path, dir_name: &str, fence: &Fence) -> bool {
    let lexically_ok = is_plain_name(dir_name)
        && is_clean_absolute(dir)
        && dir.file_name().is_some_and(|n| n == dir_name)
        && dir.parent().is_some_and(|p| p.parent().is_some());
    if !lexically_ok || within(dir, fence.untouchable) {
        return false;
    }
    // Nor anything a protected folder or the library is in.
    let dirs = forms(dir);
    !fence
        .protected
        .iter()
        .chain(fence.untouchable)
        .flat_map(|p| forms(p))
        .any(|p| dirs.iter().any(|d| p.starts_with(d)))
}

/// Whether the file at `path` may be deleted: clean and absolute, strictly inside one of the
/// package's `roots` (each already passed `may_remove`), still inside it with symlinks resolved
/// (a linked folder in between can't lead out), and not in the media library.
pub(crate) fn may_remove_file(path: &Path, roots: &[PathBuf], fence: &Fence) -> bool {
    if !is_clean_absolute(path) || within(path, fence.untouchable) {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    roots.iter().any(|root| {
        path.starts_with(root)
            && path != root
            && match (std::fs::canonicalize(parent), std::fs::canonicalize(root)) {
                (Ok(parent), Ok(root)) => parent.starts_with(root),
                // Nothing there to delete.
                _ => false,
            }
    })
}

/// Marks a folder holsdir created for a package (download and extraction folders); holds the
/// package id.
const MARKER: &str = ".holsdir";

/// Creates `dir` for package `id`, or confirms it already is that package's. A folder that
/// existed without being ours is refused: we'd extract into it, organize and delete it later.
pub(crate) async fn claim_dir(dir: &Path, id: &str) -> std::io::Result<()> {
    if owns(dir, id).await {
        return Ok(());
    }
    if let Some(parent) = dir.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    // Marked first, then renamed into place: a parallel claim (another file of the package)
    // never sees the folder without its marker.
    let tmp = dir.with_file_name(format!(".holsdir-claim-{}", crate::new_id()));
    tokio::fs::create_dir(&tmp).await?;
    let res = match tokio::fs::write(tmp.join(MARKER), id).await {
        Ok(()) => rename_new(&tmp, dir).await,
        Err(e) => Err(e),
    };
    if res.is_err() {
        let _ = tokio::fs::remove_dir_all(&tmp).await;
    }
    match res {
        Ok(()) => Ok(()),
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

/// Bytes copied between two looks at the stop signal.
const COPY_STEP: u64 = 16 << 20;

/// Copies into a new file; never truncates an existing one. Can take minutes, so it stops when
/// cancelled. `to` appears once the copy is complete: a restart halfway leaves a hidden file, which
/// the next try replaces, and not half a video in the library.
// shortcut: stays behind if there is no next try (the package is removed after the crash); sweep the
// library folders at startup if that ever adds up.
pub(crate) async fn copy_new(
    from: &Path,
    to: &Path,
    cancel: &CancellationToken,
) -> std::io::Result<()> {
    if tokio::fs::symlink_metadata(to).await.is_ok() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    let id = crate::api::auth::sha256_hex(&from.to_string_lossy());
    let partial = to.with_file_name(format!(".holsdir-{}", &id[..16]));
    let _ = tokio::fs::remove_file(&partial).await;
    let src = Arc::new(tokio::fs::File::open(from).await?.into_std().await);
    let dst = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .await?;
    let dst = Arc::new(dst.into_std().await);
    let copy = async {
        // std's copy, unlike tokio's 8 KB at a time, lets the kernel move the data.
        loop {
            let (src, dst) = (src.clone(), dst.clone());
            let step = move || std::io::copy(&mut (&*src).take(COPY_STEP), &mut &*dst);
            if tokio::task::spawn_blocking(step).await?? == 0 {
                break;
            }
        }
        tokio::task::spawn_blocking(move || dst.sync_all()).await??;
        rename_new(&partial, to).await
    };
    let res = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(std::io::Error::other("cancelled")),
        r = copy => r,
    };
    if res.is_err() {
        let _ = tokio::fs::remove_file(&partial).await;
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

    fn fence<'a>(protected: &'a [PathBuf], untouchable: &'a [PathBuf]) -> Fence<'a> {
        Fence {
            protected,
            untouchable,
        }
    }

    /// `may_remove` with only protected folders.
    fn may_go(dir: &Path, name: &str, protected: &[PathBuf]) -> bool {
        may_remove(dir, name, &fence(protected, &[]))
    }

    #[test]
    fn package_folder_may_go() {
        let protected = [p("/extract"), p("/dl"), p("/dl/.incomplete")];
        assert!(may_go(&p("/extract/Pkg"), "Pkg", &protected));
        assert!(may_go(&p("/dl/Pkg"), "Pkg", &protected));
        assert!(may_go(&p("/dl/.incomplete/Pkg"), "Pkg", &protected));
    }

    #[test]
    fn nothing_in_the_media_library_goes() {
        let media = [p("/media")];
        let f = fence(&[], &media);
        assert!(!may_remove(&p("/media/movies/Pkg"), "Pkg", &f));
        assert!(!may_remove(&p("/media/Pkg"), "Pkg", &f));
        assert!(!may_remove(&p("/media"), "media", &f));
        assert!(may_remove(&p("/dl/Pkg"), "Pkg", &f));
        // A package folder the library was put into.
        let inner = [p("/dl/Pkg/library")];
        assert!(!may_remove(&p("/dl/Pkg"), "Pkg", &fence(&[], &inner)));
    }

    #[test]
    fn package_names_from_the_usual_suspects_never_escape() {
        let protected = [p("/dl"), p("/dl/.incomplete")];
        let base = p("/dl/.incomplete");
        for name in [
            "",
            " ",
            ".",
            "..",
            "../..",
            "../../",
            "/etc/passwd",
            "/",
            "a/../..",
            "\\..",
        ] {
            #[allow(clippy::join_absolute_paths)] // exactly the trap being tested
            let dir = base.join(name);
            assert!(
                !may_go(&dir, name, &protected),
                "{name:?} -> {}",
                dir.display()
            );
        }
        // What `http::sanitize` makes of them is harmless.
        for name in ["", "..", "../../", "/etc/passwd", " . "] {
            let clean = crate::engine::http::sanitize(name);
            assert!(is_plain_name(&clean), "{name:?} -> {clean:?}");
            assert!(may_go(&base.join(&clean), &clean, &protected), "{clean:?}");
        }
    }

    #[test]
    fn files_only_inside_the_package() {
        let dir = std::env::temp_dir().join(format!("holsdir-guard-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pkg = dir.join("dl/Pkg");
        std::fs::create_dir_all(pkg.join("sub")).unwrap();
        std::fs::create_dir_all(dir.join("media/Show")).unwrap();
        std::fs::write(pkg.join("a.rar"), "x").unwrap();
        std::fs::write(dir.join("media/Show/ep.mkv"), "users").unwrap();
        // A folder inside the package that is a link into the library.
        std::os::unix::fs::symlink(dir.join("media/Show"), pkg.join("link")).unwrap();
        let roots = [pkg.clone()];
        let media = [dir.join("media")];
        let f = fence(&[], &media);

        assert!(may_remove_file(&pkg.join("a.rar"), &roots, &f));
        assert!(!may_remove_file(&pkg, &roots, &f), "the root itself");
        assert!(
            !may_remove_file(&pkg.join("link/ep.mkv"), &roots, &f),
            "through a link"
        );
        assert!(!may_remove_file(&pkg.join("../Other/a.rar"), &roots, &f));
        assert!(!may_remove_file(&pkg.join("sub/../a.rar"), &roots, &f));
        assert!(!may_remove_file(&dir.join("media/Show/ep.mkv"), &roots, &f));
        assert!(!may_remove_file(&p("relative/a.rar"), &roots, &f));
        // The library inside the package folder (odd settings): still off limits.
        let inner = [pkg.join("sub")];
        std::fs::write(pkg.join("sub/x"), "users").unwrap();
        assert!(!may_remove_file(
            &pkg.join("sub/x"),
            &roots,
            &fence(&[], &inner)
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn empty_or_odd_names_never_reach_the_parent() {
        let protected = [p("/media/movies"), p("/dl")];
        // `"/media/movies".join("")` is `/media/movies/`: the library itself.
        assert!(!may_go(&p("/media/movies").join(""), "", &protected));
        assert!(!may_go(&p("/media/movies/"), "", &protected));
        assert!(!may_go(&p("/media/movies/.."), "..", &protected));
        assert!(!may_go(&p("/media/movies/."), ".", &protected));
        assert!(!may_go(&p("/media/movies/Pkg/.."), "..", &protected));
        #[allow(clippy::join_absolute_paths)] // exactly the trap being tested
        let root = p("/media/movies").join("/");
        assert!(!may_go(&root, "/", &protected));
        assert!(!may_go(&p("/"), "", &protected));
        assert!(!may_go(&p("/media"), "media", &protected));
        assert!(!may_go(&p("relative/Pkg"), "Pkg", &protected));
    }

    #[test]
    fn protected_folders_and_their_parents_never_go() {
        let protected = [p("/media/movies"), p("/dl")];
        // A package named like the library folder, sitting right above it.
        assert!(!may_go(&p("/media/movies"), "movies", &protected));
        assert!(!may_go(&p("/dl"), "dl", &protected));
        // Media folder configured inside a package's folder.
        let inside = [p("/dl/Pkg/library")];
        assert!(!may_go(&p("/dl/Pkg"), "Pkg", &inside));
        // The folder must carry the package's name.
        assert!(!may_go(&p("/media/movies/Other"), "Pkg", &protected));
    }

    #[test]
    fn symlinked_spellings_are_caught() {
        let dir = std::env::temp_dir().join(format!("holsdir-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("real/movies")).unwrap();
        std::os::unix::fs::symlink(dir.join("real/movies"), dir.join("Pkg")).unwrap();
        // `Pkg` is the library under another name.
        assert!(!may_go(&dir.join("Pkg"), "Pkg", &[dir.join("real/movies")]));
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
        let err = copy_new(&dir.join("a"), &dir.join("b"), &CancellationToken::new())
            .await
            .unwrap_err();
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
