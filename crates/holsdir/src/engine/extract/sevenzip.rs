//! Runs the 7-Zip command line tool (`7zz`, or `7z` with the RAR codec).
//!
//! Passwords are passed as `-p<password>`, which makes them visible in the process list
//! while 7-Zip runs; 7-Zip offers no non-interactive alternative.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::settings::Priority;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// Used where "no password" is meant: an empty `-p` would make 7-Zip prompt.
pub const NO_PASSWORD: &str = "holsdir-no-password";

/// Most a listing may take up, about 300,000 entries.
const MAX_LISTING: u64 = 128 << 20;

static PERCENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{1,3})%").unwrap());

#[derive(Debug, Clone)]
pub struct SevenZip {
    pub path: PathBuf,
    /// As it reports itself, for the System page.
    pub version: Option<String>,
    /// `nice` and `ionice`, for low priority extraction; either may be missing.
    nice: Option<PathBuf>,
    ionice: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    pub encrypted: bool,
    /// Target of a symbolic or hard link entry.
    pub link: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Error {
    WrongPassword,
    /// Not an archive, damaged, or a missing volume.
    Failed(String),
}

impl SevenZip {
    /// Looks for 7-Zip in PATH. `7za` is skipped: it can't read RAR.
    pub fn find() -> Option<Self> {
        let path = find_in_path("7zz").or_else(|| find_in_path("7z"))?;
        Some(Self {
            // Without arguments it prints its banner and usage, and exits.
            version: tool_version(&path, &[]),
            path,
            nice: find_in_path("nice"),
            ionice: find_in_path("ionice"),
        })
    }

    fn cmd(&self) -> Command {
        self.cmd_with_priority(Priority::Normal)
    }

    /// `nice` and `ionice` exec into 7-Zip, so the pid (and `kill_on_drop`) stays 7-Zip's.
    fn cmd_with_priority(&self, priority: Priority) -> Command {
        let (niceness, io_class) = match priority {
            Priority::Normal => ("0", &[][..]),
            // Best-effort class, lowest level of it.
            Priority::Low => ("10", &["-c", "2", "-n", "7"][..]),
            Priority::Lowest => ("19", &["-c", "3"][..]),
        };
        let mut c = match (&self.nice, &self.ionice) {
            (Some(nice), ionice) if priority != Priority::Normal => {
                let mut c = Command::new(nice);
                c.args(["-n", niceness]);
                if let Some(ionice) = ionice {
                    // -t: carry on at normal disk priority where it can't be set.
                    c.arg(ionice).args(io_class).arg("-t");
                }
                c.arg(&self.path);
                c
            }
            _ => Command::new(&self.path),
        };
        // No terminal, no prompts: a password question would hang forever.
        c.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        c
    }

    /// Lists entries (`l -slt`).
    pub async fn list(&self, archive: &Path, password: &str) -> Result<Vec<Entry>, Error> {
        let failed = |e| Error::Failed(format!("running 7-Zip: {e}"));
        let mut child = self
            .cmd()
            .args(["l", "-slt", "-y", &format!("-p{password}"), "--"])
            .arg(archive)
            .spawn()
            .map_err(failed)?;
        let mut stdout = child.stdout.take().expect("piped").take(MAX_LISTING);
        let mut stderr = child.stderr.take().expect("piped");
        let err_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf).await;
            buf
        });
        let mut out = Vec::new();
        stdout.read_to_end(&mut out).await.map_err(failed)?;
        if out.len() as u64 == MAX_LISTING {
            // Dropping the child kills it.
            return Err(Error::Failed("too many files in the archive".into()));
        }
        let status = child.wait().await.map_err(failed)?;
        let text = String::from_utf8_lossy(&out);
        if !status.success() {
            let err = err_task.await.unwrap_or_default();
            let err = String::from_utf8_lossy(&err);
            return Err(classify_failure(&format!("{text}\n{err}")));
        }
        let mut entries = parse_listing(&text);
        // bz2 and xz don't store the name of what they hold.
        for e in entries.iter_mut().filter(|e| e.path.is_empty()) {
            e.path = unpacked_name(archive).unwrap_or_default();
        }
        entries.retain(|e| !e.path.is_empty());
        Ok(entries)
    }

    /// Tests one entry with the password; cheap way to check a password.
    pub async fn test(&self, archive: &Path, password: &str, entry: &str) -> Result<(), Error> {
        let out = self
            .cmd()
            .args(["t", "-y", &format!("-p{password}"), "--"])
            .arg(archive)
            .arg(entry)
            .output()
            .await
            .map_err(|e| Error::Failed(format!("running 7-Zip: {e}")))?;
        if out.status.success() {
            return Ok(());
        }
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        Err(classify_failure(&text))
    }

    /// Extracts into `out_dir`, renaming instead of overwriting existing files.
    /// `threads`: 0 = 7-Zip's default (all cores). Stopped once it wrote more than `max_bytes`
    /// or the disk has less than `min_free` bytes left: the sizes an archive lists can be wrong.
    #[allow(clippy::too_many_arguments)]
    pub async fn extract(
        &self,
        archive: &Path,
        password: &str,
        out_dir: &Path,
        threads: u32,
        priority: Priority,
        max_bytes: u64,
        min_free: u64,
        mut progress: impl FnMut(u8),
    ) -> Result<(), Error> {
        let mut cmd = self.cmd_with_priority(priority);
        if threads > 0 {
            cmd.arg(format!("-mmt={threads}"));
        }
        let mut child = cmd
            .args([
                "x",
                "-y",
                "-aou",
                "-bsp1",
                "-bso0",
                &format!("-p{password}"),
            ])
            .arg(format!("-o{}", out_dir.display()))
            .arg("--")
            .arg(archive)
            .spawn()
            .map_err(|e| Error::Failed(format!("running 7-Zip: {e}")))?;
        let mut stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let err_task = tokio::spawn(async move {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s).await;
            s
        });
        // Progress arrives as "  42% 3 - name" with backspaces/carriage returns in between.
        let mut buf = [0u8; 4096];
        let mut last = (0u8, Instant::now() - Duration::from_secs(1));
        let mut tail = String::new();
        let mut watch = tokio::time::interval(Duration::from_millis(250));
        loop {
            let n = tokio::select! {
                n = stdout.read(&mut buf) => n.unwrap_or(0),
                _ = watch.tick() => {
                    if let Some(why) = over_limit(child.id(), out_dir, max_bytes, min_free) {
                        // Waits until it's gone, so the caller can clean up behind it.
                        let _ = child.kill().await;
                        return Err(Error::Failed(why));
                    }
                    continue;
                }
            };
            if n == 0 {
                break;
            }
            tail.push_str(&String::from_utf8_lossy(&buf[..n]));
            if let Some(p) = PERCENT
                .captures_iter(&tail)
                .last()
                .and_then(|c| c[1].parse::<u8>().ok())
                && p != last.0
                && last.1.elapsed() >= Duration::from_millis(500)
            {
                last = (p, Instant::now());
                progress(p.min(100));
            }
            if tail.len() > 256 {
                // File names are in there too: a cut inside a character would panic.
                tail.drain(..tail.ceil_char_boundary(tail.len() - 64));
            }
        }
        let status = child
            .wait()
            .await
            .map_err(|e| Error::Failed(e.to_string()))?;
        let err = err_task.await.unwrap_or_default();
        if status.success() {
            progress(100);
            Ok(())
        } else {
            Err(classify_failure(&err))
        }
    }
}

/// Why the running extraction has to stop, if it has to.
fn over_limit(pid: Option<u32>, out_dir: &Path, max_bytes: u64, min_free: u64) -> Option<String> {
    if free_space(out_dir).is_some_and(|free| free < min_free) {
        return Some(format!(
            "stopped: less than {} left on the disk",
            size(min_free)
        ));
    }
    let io = std::fs::read_to_string(format!("/proc/{}/io", pid?)).ok()?;
    (written(&io)? > max_bytes).then(|| {
        format!(
            "stopped after unpacking {}: looks like an archive bomb",
            size(max_bytes)
        )
    })
}

/// Bytes written so far, from `/proc/<pid>/io`.
fn written(io: &str) -> Option<u64> {
    io.lines()
        .find_map(|l| l.strip_prefix("wchar: "))?
        .trim()
        .parse()
        .ok()
}

/// None where it isn't known; some network and FUSE file systems report a size of 0.
pub fn free_space(dir: &Path) -> Option<u64> {
    let s = rustix::fs::statvfs(dir).ok()?;
    (s.f_blocks > 0).then_some(s.f_bavail * s.f_frsize)
}

/// For messages: "12.3 GB", counted in 1024s like the web UI.
pub fn size(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
}

/// What 7-Zip names the content of a compressed tar that doesn't store a name.
fn unpacked_name(archive: &Path) -> Option<String> {
    let name = archive.file_name()?.to_str()?;
    let (stem, ext) = name.rsplit_once('.')?;
    match ext.to_ascii_lowercase().as_str() {
        "gz" | "bz2" | "xz" | "zst" => Some(stem.to_string()),
        "tgz" | "tbz" | "tbz2" | "txz" => Some(format!("{stem}.tar")),
        _ => None,
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}

static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+\.\d+(?:\.\d+)*").unwrap());

/// The first version number a tool prints ("7-Zip (z) 24.08 (x64)", "MediaInfoLib - v24.06").
/// Run once at startup, when the tools are looked up.
pub(crate) fn tool_version(path: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(path)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    version_in(&String::from_utf8_lossy(&out.stdout))
}

fn version_in(text: &str) -> Option<String> {
    VERSION.find(text).map(|m| m.as_str().to_owned())
}

fn classify_failure(text: &str) -> Error {
    let lower = text.to_lowercase();
    if lower.contains("wrong password")
        || lower.contains("can not open encrypted archive")
        || lower.contains("cannot open encrypted archive")
    {
        return Error::WrongPassword;
    }
    let msg = text
        .lines()
        .map(str::trim)
        .filter(|l| {
            // "Errors: 1" and "ERRORS:" only announce the lines that say something.
            (l.contains("ERROR") || l.contains("Error")) && !l.to_lowercase().starts_with("errors:")
                || l.contains("Missing volume")
                || l.contains("Unexpected end")
                || l.contains("No space left")
        })
        .take(3)
        .collect::<Vec<_>>()
        .join("; ");
    // What it means first, 7-Zip's own words after it.
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    let why = if has(&["no space left", "not enough space"]) {
        "the disk is full"
    } else if has(&["permission denied", "read-only file system"]) {
        "the extraction folder can't be written"
    } else if has(&["missing volume"]) {
        "a part of the archive is missing"
    } else if has(&[
        "crc failed",
        "data error",
        "headers error",
        "unexpected end",
        "open the file as",
        "is not archive",
    ]) {
        "the archive is damaged"
    } else {
        "7-Zip failed"
    };
    Error::Failed(if msg.is_empty() {
        why.into()
    } else {
        format!("{why} ({msg})")
    })
}

/// Parses `7z l -slt` output: blocks of `Key = Value` lines after the `----------` line. The
/// path is empty for formats that don't store one.
pub fn parse_listing(text: &str) -> Vec<Entry> {
    let Some((_, body)) = text.split_once("\n----------") else {
        return Vec::new();
    };
    body.split("\n\n")
        .filter_map(|block| {
            let mut e = Entry::default();
            let mut is_entry = false;
            for line in block.lines() {
                let Some((k, v)) = line.split_once(" = ") else {
                    continue;
                };
                match k.trim() {
                    "Path" => {
                        e.path = v.to_string();
                        is_entry = true;
                    }
                    "Size" => {
                        e.size = v.trim().parse().unwrap_or(0);
                        is_entry = true;
                    }
                    "Folder" => e.is_dir = v.trim() == "+",
                    "Attributes" => e.is_dir |= v.starts_with('D'),
                    "Encrypted" => e.encrypted = v.trim() == "+",
                    "Symbolic Link" | "Hard Link" if !v.trim().is_empty() => {
                        e.link = Some(v.trim().to_string())
                    }
                    _ => {}
                }
            }
            is_entry.then_some(e)
        })
        .collect()
}

/// Entries that would land outside the target directory (absolute paths, `..`, or links
/// pointing out). 7-Zip guards against most of these itself; we refuse such archives anyway.
pub fn unsafe_entry(entries: &[Entry]) -> Option<&Entry> {
    let bad = |p: &str| {
        let p = p.replace('\\', "/");
        p.starts_with('/') || p.split('/').any(|c| c == "..") || p.chars().nth(1) == Some(':')
    };
    entries
        .iter()
        .find(|e| bad(&e.path) || e.link.as_deref().is_some_and(bad))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_wraps_in_nice_and_ionice() {
        let args = |z: &SevenZip, p| {
            let c = z.cmd_with_priority(p);
            let c = c.as_std();
            std::iter::once(c.get_program())
                .chain(c.get_args())
                .map(|a| a.to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut z = SevenZip {
            path: "/bin/7z".into(),
            version: None,
            nice: Some("/bin/nice".into()),
            ionice: Some("/bin/ionice".into()),
        };
        assert_eq!(args(&z, Priority::Normal), "/bin/7z");
        assert_eq!(
            args(&z, Priority::Low),
            "/bin/nice -n 10 /bin/ionice -c 2 -n 7 -t /bin/7z"
        );
        assert_eq!(
            args(&z, Priority::Lowest),
            "/bin/nice -n 19 /bin/ionice -c 3 -t /bin/7z"
        );
        z.ionice = None;
        assert_eq!(args(&z, Priority::Lowest), "/bin/nice -n 19 /bin/7z");
        z.nice = None;
        assert_eq!(args(&z, Priority::Lowest), "/bin/7z");
    }

    const LISTING: &str = "\
7-Zip 25.00

Listing archive: a.7z

--
Path = a.7z
Type = 7z

----------
Path = movie.bin
Size = 1024
Attributes = A
Encrypted = +

Path = sub
Size = 0
Attributes = D
Encrypted = -

Path = sub/link
Size = 0
Symbolic Link = ../../etc
Encrypted = -
";

    #[test]
    fn parses_slt() {
        let e = parse_listing(LISTING);
        assert_eq!(e.len(), 3);
        assert_eq!(
            (e[0].path.as_str(), e[0].size, e[0].encrypted, e[0].is_dir),
            ("movie.bin", 1024, true, false)
        );
        assert!(e[1].is_dir);
        assert_eq!(e[2].link.as_deref(), Some("../../etc"));
        assert_eq!(unsafe_entry(&e).unwrap().path, "sub/link");
        assert!(unsafe_entry(&e[..2]).is_none());
    }

    #[test]
    fn compressed_tars_without_a_name() {
        // As 7-Zip lists a .tar.xz and a .tar.bz2.
        let e = parse_listing("x\n----------\nSize = 1000000\nPacked Size = 272\n\n");
        assert_eq!((e.len(), e[0].path.as_str(), e[0].size), (1, "", 1000000));
        let e = parse_listing("x\n----------\nSize = \nPacked Size = \n\n");
        assert_eq!((e.len(), e[0].size), (1, 0));
        let name = |a: &str| unpacked_name(Path::new(a));
        assert_eq!(name("/d/a.tar.xz").as_deref(), Some("a.tar"));
        assert_eq!(name("/d/a.TBZ2").as_deref(), Some("a.tar"));
        assert_eq!(name("/d/a.7z"), None);
    }

    #[test]
    fn stops_when_the_disk_fills_up() {
        let dir = std::env::temp_dir();
        let why = over_limit(None, &dir, u64::MAX, u64::MAX).unwrap();
        assert!(why.contains("left on the disk"), "{why}");
        assert_eq!(over_limit(None, &dir, u64::MAX, 0), None);
    }

    #[test]
    fn written_bytes() {
        assert_eq!(
            written("rchar: 5\nwchar: 1999471088\nsyscr: 36"),
            Some(1999471088)
        );
        assert_eq!(written(""), None);
    }

    #[test]
    fn failures() {
        assert_eq!(
            classify_failure("ERROR: Wrong password : x"),
            Error::WrongPassword
        );
        assert_eq!(
            classify_failure("Can not open encrypted archive. Wrong password?"),
            Error::WrongPassword
        );
        assert!(
            matches!(classify_failure("ERROR: Missing volume : a.7z.002"), Error::Failed(m) if m.starts_with("a part of the archive is missing") && m.contains("a.7z.002"))
        );
        let listing = "ERROR: /a.7z : /a.7z\nOpen ERROR: Cannot open the file as [7z] archive\nERRORS:\nIs not archive\nErrors: 1";
        assert_eq!(
            classify_failure(listing),
            Error::Failed("the archive is damaged (ERROR: /a.7z : /a.7z; Open ERROR: Cannot open the file as [7z] archive)".into())
        );
        assert!(
            matches!(classify_failure("ERROR: CRC Failed : a.mkv"), Error::Failed(m) if m.starts_with("the archive is damaged"))
        );
    }

    #[test]
    fn version_from_banner() {
        let seven = "\n7-Zip (z) 24.08 (x64) : Copyright (c) 1999-2024 Igor Pavlov : 2024-08-11\n";
        assert_eq!(version_in(seven).as_deref(), Some("24.08"));
        let p7zip = "\n7-Zip [64] 16.02 : Copyright (c) 1999-2016 Igor Pavlov : 2016-05-21\n";
        assert_eq!(version_in(p7zip).as_deref(), Some("16.02"));
        let mediainfo = "MediaInfo Command line, \nMediaInfoLib - v24.06\n";
        assert_eq!(version_in(mediainfo).as_deref(), Some("24.06"));
        assert_eq!(version_in("usage: 7z"), None);
    }
}
