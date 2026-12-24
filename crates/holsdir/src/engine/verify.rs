//! Checksums: downloaded files are checked against the CRC32s of an SFV in the same package,
//! and RAR parts against the checksums they carry.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::db::{archives, packages as db};
use crate::model::{FileStatus, LogLevel};

use super::extract::volume::{self, Verdict};
use super::{Inner, guard};

fn is_sfv(name: &str) -> bool {
    name.to_lowercase().ends_with(".sfv")
}

/// `name crc32` lines; `;` starts a comment. Names are lowercased (SFVs come from Windows).
pub fn parse_sfv(text: &str) -> HashMap<String, u32> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with(';'))
        .filter_map(|l| {
            let (name, crc) = l.rsplit_once(char::is_whitespace)?;
            let crc = u32::from_str_radix(crc.trim(), 16).ok()?;
            Some((name.trim().replace('\\', "/").to_lowercase(), crc))
        })
        .collect()
}

pub async fn crc32_file(path: &Path) -> std::io::Result<u32> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut f = std::fs::File::open(path)?;
        let mut digest = crc32fast::Hasher::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                return Ok(digest.finalize());
            }
            digest.update(&buf[..n]);
        }
    })
    .await
    .map_err(std::io::Error::other)?
}

/// CRC32s from the package's downloaded SFVs. `dir` is where the package downloads to.
async fn known_crcs(e: &Inner, package_id: &str, dir: &Path) -> HashMap<String, u32> {
    let mut out = HashMap::new();
    let Ok(Some(p)) = db::get_package(&e.db, package_id).await else {
        return out;
    };
    for f in p
        .files
        .iter()
        .filter(|f| f.status == FileStatus::Done && is_sfv(&f.name))
    {
        if !guard::is_plain_name(&f.name) {
            continue;
        }
        if let Ok(text) = tokio::fs::read(dir.join(&f.name)).await {
            out.extend(parse_sfv(&String::from_utf8_lossy(&text)));
        }
    }
    out
}

/// Keeps an SFV and the files of its package apart, from their check until they are stored as done.
/// Files share it, an SFV has it alone. Without it, a file and its SFV that arrive together don't
/// see each other, and a broken file passes.
pub(crate) type Turn = Arc<dyn std::any::Any + Send + Sync>;

async fn turn(e: &Inner, package_id: &str, sfv: bool) -> Turn {
    let lock = {
        let mut turns = e.verify_turns.lock().unwrap();
        turns.retain(|_, lock| lock.strong_count() > 0);
        let known = turns.get(package_id).and_then(|lock| lock.upgrade());
        known.unwrap_or_else(|| {
            let lock = Arc::default();
            turns.insert(package_id.to_string(), Arc::downgrade(&lock));
            lock
        })
    };
    match sfv {
        true => Arc::new(lock.write_owned().await),
        false => Arc::new(lock.read_owned().await),
    }
}

/// Runs on every finished download, still a `.part` at `path`: an SFV checks the files that came
/// before it, any other file is checked against the SFVs there are. The caller drops the result
/// once the file is stored as done.
pub(crate) async fn after_download(
    e: &Inner,
    package_id: &str,
    dir: &Path,
    name: &str,
    path: &Path,
) -> Result<Turn, String> {
    let turn = turn(e, package_id, is_sfv(name)).await;
    if is_sfv(name) {
        sfv_arrived(e, package_id, dir, path).await;
        return Ok(turn);
    }
    check(e, package_id, dir, name, path).await?;
    // A RAR part carries checksums of its own: a broken one shows now, not when the whole set
    // is there and fails to extract.
    if volume::is_rar_volume(name) {
        match volume::check_file(path).await {
            Verdict::Corrupt(why) => return Err(format!("broken RAR part: {why}")),
            Verdict::Unknown(why) => tracing::debug!("{name}: RAR part not checked: {why}"),
            Verdict::Ok { .. } => {}
        }
    }
    Ok(turn)
}

/// Checks a finished download against the package's SFVs. `Err` says what's wrong; a file no
/// SFV lists passes.
async fn check(
    e: &Inner,
    package_id: &str,
    dir: &Path,
    name: &str,
    path: &Path,
) -> Result<(), String> {
    let crcs = known_crcs(e, package_id, dir).await;
    let Some(&want) = crcs.get(&name.to_lowercase()) else {
        return Ok(());
    };
    match crc32_file(path).await {
        Ok(got) if got == want => Ok(()),
        Ok(got) => Err(format!("CRC mismatch (SFV {want:08X}, got {got:08X})")),
        // Can't read it back: let the download error handling deal with it.
        Err(err) => Err(format!("reading it back: {err}")),
    }
}

/// An SFV arrived after some of the files it lists: checks those and queues bad ones again.
/// Files of an archive set that's registered already are left alone: their extraction may be
/// running, and a failed one can be fixed by redownloading the part.
async fn sfv_arrived(e: &Inner, package_id: &str, dir: &Path, sfv: &Path) {
    let Ok(text) = tokio::fs::read(sfv).await else {
        return;
    };
    let crcs = parse_sfv(&String::from_utf8_lossy(&text));
    let Ok(Some(p)) = db::get_package(&e.db, package_id).await else {
        return;
    };
    for f in &p.files {
        let Some(&want) = crcs.get(&f.name.to_lowercase()) else {
            continue;
        };
        if f.status != FileStatus::Done
            || in_a_set(e, package_id, &f.name).await
            || !guard::is_plain_name(&f.name)
        {
            continue;
        }
        let path: PathBuf = dir.join(&f.name);
        let Ok(got) = crc32_file(&path).await else {
            continue;
        };
        if got == want {
            continue;
        }
        // Hashing took a while: only a file that is still done and not taken up by an
        // extraction meanwhile goes again; one redownloaded or removed meanwhile is left alone.
        if !db::reset_done_file(&e.db, &f.id).await.unwrap_or(false) {
            continue;
        }
        // First thing: left there, the new download would get another name.
        if let Err(err) = e.remove_package_file(&p, &path).await {
            tracing::warn!("removing {}: {err}", path.display());
        }
        e.log(
            Some(package_id),
            LogLevel::Warn,
            &format!(
                "{}: CRC mismatch (SFV {want:08X}, got {got:08X}), downloading it again",
                f.name
            ),
        )
        .await;
        e.emit_file(&f.id).await;
    }
    e.wake();
}

/// Whether `name` is a part of one of the package's archive sets.
async fn in_a_set(e: &Inner, package_id: &str, name: &str) -> bool {
    let sets = archives::for_package(&e.db, package_id)
        .await
        .unwrap_or_default();
    for a in sets {
        if archives::parts(&e.db, &a.id)
            .await
            .unwrap_or_default()
            .iter()
            .any(|p| p == name)
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sfv_lines() {
        let m = parse_sfv(
            "; Generated by WIN-SFV32\r\n; comment\r\nMovie.Part01.rar 1a2B3c4D\r\nsub dir\\x.r00   00000001\r\n\r\nbroken line\n",
        );
        assert_eq!(m.get("movie.part01.rar"), Some(&0x1a2b3c4d));
        assert_eq!(m.get("sub dir/x.r00"), Some(&1));
        assert_eq!(m.len(), 2);
    }

    #[tokio::test]
    async fn crc_of_a_file() {
        let path = std::env::temp_dir().join(format!("holsdir-crc-{}", std::process::id()));
        std::fs::write(&path, b"123456789").unwrap();
        assert_eq!(crc32_file(&path).await.unwrap(), 0xCBF4_3926);
        let _ = std::fs::remove_file(&path);
    }
}
