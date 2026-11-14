//! Runs the 7-Zip command line tool (`7zz`, or `7z` with the RAR codec).
//!
//! Passwords are passed as `-p<password>`, which makes them visible in the process list
//! while 7-Zip runs; 7-Zip offers no non-interactive alternative.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// Used where "no password" is meant: an empty `-p` would make 7-Zip prompt.
pub const NO_PASSWORD: &str = "holsdir-no-password";

static PERCENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{1,3})%").unwrap());

#[derive(Debug, Clone)]
pub struct SevenZip {
    pub path: PathBuf,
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
        let path = std::env::var_os("PATH")?;
        for name in ["7zz", "7z"] {
            for dir in std::env::split_paths(&path) {
                let p = dir.join(name);
                if p.is_file() {
                    return Some(Self { path: p });
                }
            }
        }
        None
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(&self.path);
        // No terminal, no prompts: a password question would hang forever.
        c.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        c
    }

    /// Lists entries (`l -slt`).
    pub async fn list(&self, archive: &Path, password: &str) -> Result<Vec<Entry>, Error> {
        let out = self
            .cmd()
            .args(["l", "-slt", "-y", &format!("-p{password}"), "--"])
            .arg(archive)
            .output()
            .await
            .map_err(|e| Error::Failed(format!("running 7-Zip: {e}")))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let err = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() {
            return Err(classify_failure(&format!("{text}\n{err}")));
        }
        Ok(parse_listing(&text))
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
    pub async fn extract(
        &self,
        archive: &Path,
        password: &str,
        out_dir: &Path,
        mut progress: impl FnMut(u8),
    ) -> Result<(), Error> {
        let mut child = self
            .cmd()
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
        while let Ok(n) = stdout.read(&mut buf).await {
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
                tail = tail[tail.len() - 64..].to_string();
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
            l.starts_with("ERROR")
                || l.contains("Error")
                || l.contains("Missing volume")
                || l.contains("Unexpected end")
        })
        .take(3)
        .collect::<Vec<_>>()
        .join("; ");
    Error::Failed(if msg.is_empty() {
        "7-Zip failed".into()
    } else {
        msg
    })
}

/// Parses `7z l -slt` output: blocks of `Key = Value` lines after the `----------` line.
pub fn parse_listing(text: &str) -> Vec<Entry> {
    let Some((_, body)) = text.split_once("\n----------") else {
        return Vec::new();
    };
    body.split("\n\n")
        .filter_map(|block| {
            let mut e = Entry::default();
            let mut has_path = false;
            for line in block.lines() {
                let Some((k, v)) = line.split_once(" = ") else {
                    continue;
                };
                match k.trim() {
                    "Path" => {
                        e.path = v.to_string();
                        has_path = true;
                    }
                    "Size" => e.size = v.trim().parse().unwrap_or(0),
                    "Folder" => e.is_dir = v.trim() == "+",
                    "Attributes" => e.is_dir |= v.starts_with('D'),
                    "Encrypted" => e.encrypted = v.trim() == "+",
                    "Symbolic Link" | "Hard Link" if !v.trim().is_empty() => {
                        e.link = Some(v.trim().to_string())
                    }
                    _ => {}
                }
            }
            has_path.then_some(e)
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
            matches!(classify_failure("ERROR: Missing volume : a.7z.002"), Error::Failed(m) if m.contains("Missing volume"))
        );
    }
}
