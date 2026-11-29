//! Checks a single RAR volume on its own, as soon as it's downloaded: every file block that
//! continues in the next volume carries the CRC32 of its packed data in this volume, so a
//! broken part shows before the whole set is there and can be fetched again right away.
//!
//! Anything this can't read for sure (encrypted headers, an unknown block, a short file) is
//! `Unknown`, never `Corrupt`: a wrong verdict would download good files again and again.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const CRC32: crc::Crc<u32> = crc::Crc::<u32>::new(&crc::CRC_32_ISO_HDLC);
const RAR5: &[u8] = b"Rar!\x1a\x07\x01\x00";
const RAR4: &[u8] = b"Rar!\x1a\x07\x00";

#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// Every checksum this volume carries matched; `checked` blocks had one.
    Ok {
        checked: usize,
    },
    Corrupt(String),
    /// Not a RAR volume, or one this can't check.
    Unknown(String),
}

/// Whether the name looks like a RAR volume (`.rar`, `.partN.rar`, `.r00`).
pub fn is_rar_volume(name: &str) -> bool {
    let n = name.to_lowercase();
    n.ends_with(".rar")
        || n.rsplit_once(".r").is_some_and(|(_, ext)| {
            (2..=3).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_digit())
        })
}

pub async fn check_file(path: &Path) -> Verdict {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || check(&path))
        .await
        .unwrap_or_else(|e| Verdict::Unknown(e.to_string()))
}

pub fn check(path: &Path) -> Verdict {
    scan(path, &mut Vec::new())
}

/// `check`, also listing the byte ranges whose checksum matched.
fn scan(path: &Path, checked: &mut Vec<std::ops::Range<u64>>) -> Verdict {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) => return Verdict::Unknown(e.to_string()),
    };
    let len = match file.metadata() {
        Ok(m) => m.len(),
        Err(e) => return Verdict::Unknown(e.to_string()),
    };
    let mut r = BufReader::with_capacity(1 << 20, file);
    let mut sig = [0u8; 8];
    if r.read_exact(&mut sig).is_err() {
        return Verdict::Unknown("too short".into());
    }
    let res = if sig == RAR5 {
        rar5(&mut r, len, checked)
    } else if sig[..7] == *RAR4 {
        rar4(&mut r, len, checked)
    } else {
        return Verdict::Unknown("not a RAR volume (or SFX)".into());
    };
    res.unwrap_or_else(Verdict::Unknown)
}

/// Reads a RAR5 variable-length integer.
fn vint(buf: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut v: u64 = 0;
    for shift in (0..64).step_by(7) {
        let b = *buf.get(*pos).ok_or("header ends early")?;
        *pos += 1;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err("bad number".into())
}

fn u32_at(buf: &[u8], pos: &mut usize) -> Result<u32, String> {
    let b = buf.get(*pos..*pos + 4).ok_or("header ends early")?;
    *pos += 4;
    Ok(u32::from_le_bytes(b.try_into().unwrap()))
}

/// CRC32 of the next `n` bytes; `None` if the file ends first.
fn crc_of(r: &mut impl Read, mut n: u64) -> Option<u32> {
    let mut digest = CRC32.digest();
    let mut buf = vec![0u8; 1 << 20];
    while n > 0 {
        let want = n.min(buf.len() as u64) as usize;
        let got = r.read(&mut buf[..want]).ok()?;
        if got == 0 {
            return None;
        }
        digest.update(&buf[..got]);
        n -= got as u64;
    }
    Some(digest.finalize())
}

fn rar5(
    r: &mut BufReader<File>,
    len: u64,
    checked: &mut Vec<std::ops::Range<u64>>,
) -> Result<Verdict, String> {
    loop {
        let start = r.stream_position().map_err(|e| e.to_string())?;
        if start >= len {
            return Err("no end-of-archive block".into());
        }
        // CRC32, then the header size as a vint (at most 3 bytes for the 2 MB header limit).
        let mut head = [0u8; 7];
        let n = r.read(&mut head).map_err(|e| e.to_string())?;
        if n < 5 {
            return Err("file ends inside a header".into());
        }
        let crc = u32::from_le_bytes(head[..4].try_into().unwrap());
        let mut pos = 4;
        let size = vint(&head[..n], &mut pos)?;
        if size == 0 || size > 2 * 1024 * 1024 {
            return Err(format!("implausible header size {size}"));
        }
        // The CRC covers the size field and the header data.
        r.seek(SeekFrom::Start(start + 4))
            .map_err(|e| e.to_string())?;
        let mut header = vec![0u8; (pos - 4) + size as usize];
        r.read_exact(&mut header)
            .map_err(|_| "file ends inside a header".to_string())?;
        if CRC32.checksum(&header) != crc {
            return Ok(Verdict::Corrupt(format!("damaged header at byte {start}")));
        }
        let mut p = pos - 4;
        let kind = vint(&header, &mut p)?;
        let flags = vint(&header, &mut p)?;
        let extra_size = if flags & 0x0001 != 0 {
            vint(&header, &mut p)?
        } else {
            0
        };
        let data_size = if flags & 0x0002 != 0 {
            vint(&header, &mut p)?
        } else {
            0
        };
        match kind {
            // Main archive header, service headers (comments, recovery records), end.
            1 | 3 => {}
            5 => {
                return Ok(Verdict::Ok {
                    checked: checked.len(),
                });
            }
            4 => return Err("encrypted headers".into()),
            2 => {
                let file_flags = vint(&header, &mut p)?;
                let _unpacked = vint(&header, &mut p)?;
                let _attributes = vint(&header, &mut p)?;
                if file_flags & 0x0002 != 0 {
                    u32_at(&header, &mut p)?; // mtime
                }
                let data_crc = if file_flags & 0x0004 != 0 {
                    Some(u32_at(&header, &mut p)?)
                } else {
                    None
                };
                // Continues in the next volume: the CRC is of this volume's packed data.
                // With encryption it may be a MAC instead; those are left alone.
                let continues = flags & 0x0010 != 0;
                let extra_at = header.len() - extra_size as usize;
                let encrypted = extra_records(&header[extra_at..])?.contains(&0x01);
                if let (true, false, Some(want)) = (continues, encrypted, data_crc) {
                    let at = r.stream_position().map_err(|e| e.to_string())?;
                    let got = crc_of(r, data_size).ok_or("file ends inside packed data")?;
                    if got != want {
                        return Ok(Verdict::Corrupt(format!(
                            "packed data of block at byte {start}: CRC {got:08X}, expected {want:08X}"
                        )));
                    }
                    checked.push(at..at + data_size);
                    continue;
                }
            }
            other => return Err(format!("unknown block type {other}")),
        }
        r.seek(SeekFrom::Current(data_size as i64))
            .map_err(|e| e.to_string())?;
    }
}

/// The record types in a RAR5 extra area.
fn extra_records(mut area: &[u8]) -> Result<Vec<u64>, String> {
    let mut types = Vec::new();
    while !area.is_empty() {
        let mut p = 0;
        let size = vint(area, &mut p)? as usize;
        let body = area.get(p..p + size).ok_or("bad extra record")?;
        let mut q = 0;
        types.push(vint(body, &mut q)?);
        area = &area[p + size..];
    }
    Ok(types)
}

fn rar4(
    r: &mut BufReader<File>,
    len: u64,
    checked: &mut Vec<std::ops::Range<u64>>,
) -> Result<Verdict, String> {
    // The 7-byte marker block; the first header follows it.
    r.seek(SeekFrom::Start(7)).map_err(|e| e.to_string())?;
    loop {
        let start = r.stream_position().map_err(|e| e.to_string())?;
        if start >= len {
            // Old archives may end without an end block.
            return Ok(Verdict::Ok {
                checked: checked.len(),
            });
        }
        let mut fixed = [0u8; 7];
        r.read_exact(&mut fixed)
            .map_err(|_| "file ends inside a header".to_string())?;
        let crc = u16::from_le_bytes([fixed[0], fixed[1]]);
        let kind = fixed[2];
        let flags = u16::from_le_bytes([fixed[3], fixed[4]]);
        let size = u16::from_le_bytes([fixed[5], fixed[6]]) as usize;
        if size < 7 {
            return Err(format!("implausible header size {size}"));
        }
        let mut header = fixed.to_vec();
        header.resize(size, 0);
        r.read_exact(&mut header[7..])
            .map_err(|_| "file ends inside a header".to_string())?;
        // Low 16 bits of the CRC32 of the header after its CRC field.
        if CRC32.checksum(&header[2..]) as u16 != crc {
            return Ok(Verdict::Corrupt(format!("damaged header at byte {start}")));
        }
        let mut p = 7;
        let mut data_size: u64 = if flags & 0x8000 != 0 {
            u64::from(u32_at(&header, &mut p)?)
        } else {
            0
        };
        match kind {
            // Main header: encrypted headers can't be followed.
            0x73 if flags & 0x0080 != 0 => return Err("encrypted headers".into()),
            0x7b => {
                return Ok(Verdict::Ok {
                    checked: checked.len(),
                });
            }
            0x74 => {
                // PACK_SIZE was read as the data size; then UNP_SIZE, HOST_OS, FILE_CRC,
                // FTIME, UNP_VER, METHOD, NAME_SIZE, ATTR, and the high size halves if flagged.
                p += 4 + 1;
                let want = u32_at(&header, &mut p)?;
                p += 4;
                let unp_ver = *header.get(p).ok_or("header ends early")?;
                p += 1 + 1 + 2 + 4;
                if flags & 0x0100 != 0 {
                    data_size |= u64::from(u32_at(&header, &mut p)?) << 32;
                }
                // Continues in the next volume: FILE_CRC is of this volume's packed data
                // (from RAR 2.0 on; 0xFFFFFFFF means none).
                let continues = flags & 0x0002 != 0;
                if continues && unp_ver >= 20 && want != u32::MAX {
                    let at = r.stream_position().map_err(|e| e.to_string())?;
                    let got = crc_of(r, data_size).ok_or("file ends inside packed data")?;
                    if got != want {
                        return Ok(Verdict::Corrupt(format!(
                            "packed data of block at byte {start}: CRC {got:08X}, expected {want:08X}"
                        )));
                    }
                    checked.push(at..at + data_size);
                    continue;
                }
            }
            0x72..=0x7a => {}
            other => return Err(format!("unknown block type {other:#x}")),
        }
        r.seek(SeekFrom::Current(data_size as i64))
            .map_err(|e| e.to_string())?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Built from part 1 of a real 5-part RAR5 release (1 GB volumes): its file headers as
    /// they were, names replaced, the two small stored files zeroed (CRCs to match), the comment
    /// our own (stored), the big file's packed data cut to 1000 bytes with its CRC set to match,
    /// the quick-open block and its locator left out, trailing bytes after the end block kept.
    /// 7-Zip reads it like the real volume. On the real parts the checker matched all four
    /// per-volume CRCs and caught a flipped byte in a copy of part 2.
    fn fixture() -> Vec<u8> {
        std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/rar5-volume.part1.rar"
        ))
        .unwrap()
    }

    fn check_bytes(name: &str, data: &[u8]) -> Verdict {
        // Tests run in parallel and share names: one file per call.
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("holsdir-vol-{}-{n}-{name}", std::process::id()));
        std::fs::write(&path, data).unwrap();
        let v = check(&path);
        let _ = std::fs::remove_file(&path);
        v
    }

    #[test]
    fn intact_volume() {
        assert_eq!(check_bytes("ok", &fixture()), Verdict::Ok { checked: 1 });
    }

    #[test]
    fn broken_packed_data() {
        let mut d = fixture();
        // Inside the big file's packed data (after its 159-byte header at 744).
        d[744 + 159 + 500] ^= 0x01;
        assert!(
            matches!(check_bytes("data", &d), Verdict::Corrupt(m) if m.contains("packed data"))
        );
    }

    #[test]
    fn broken_header() {
        // Main header, comment header, the big file's header.
        for at in [12, 20, 800] {
            let mut d = fixture();
            d[at] ^= 0x01;
            assert!(
                matches!(check_bytes("hdr", &d), Verdict::Corrupt(ref m) if m.contains("header")),
                "byte {at}"
            );
        }
    }

    /// Sets made from a 40 kB random file and a 9.5 kB text file, 16 kB volumes: `rar5/` with
    /// RAR 7 (`-ma5`), `rar4/` with RAR 6.24 (`-ma4`). Stored (-m0), compressed (-m5), with a
    /// password (-psecret), with encrypted headers (-hpsecret), with a recovery record
    /// (-rr10%); `rar4/old` with old-style names (-vn: .rar, .r00, .r01).
    fn generated(format: &str, set: &str) -> Vec<(String, Vec<u8>)> {
        let dir = format!("{}/tests/fixtures/{format}", env!("CARGO_MANIFEST_DIR"));
        let mut parts: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(&format!("{set}.")))
            .collect();
        // Volume order; `old.rar` comes before `old.r00`.
        parts.sort_by_key(|n| (!n.ends_with(".rar") || n.contains(".part"), n.clone()));
        assert!(parts.len() >= 3, "{format}/{set}: {parts:?}");
        parts
            .into_iter()
            .map(|n| {
                let data = std::fs::read(format!("{dir}/{n}")).unwrap();
                (n, data)
            })
            .collect()
    }

    /// Sets whose split parts carry plain CRCs. RAR5 keys them with the password; RAR4 doesn't.
    const CHECKABLE: [(&str, &str); 8] = [
        ("rar5", "store"),
        ("rar5", "comp"),
        ("rar5", "rr"),
        ("rar4", "store"),
        ("rar4", "comp"),
        ("rar4", "rr"),
        ("rar4", "pw"),
        ("rar4", "old"),
    ];

    #[test]
    fn generated_sets_check_out() {
        for (format, set) in CHECKABLE {
            let parts = generated(format, set);
            let last = parts.len() - 1;
            for (i, (name, data)) in parts.iter().enumerate() {
                let v = check_bytes(name, data);
                // The last part's file CRC is of the unpacked file: nothing to check alone.
                let want = if i == last { 0 } else { 1 };
                assert!(
                    matches!(v, Verdict::Ok { checked } if checked >= want),
                    "{format}/{name}: {v:?}"
                );
            }
        }
        // RAR5 with a password keys its checksums: left alone, never "corrupt".
        for (name, data) in generated("rar5", "pw") {
            assert_eq!(
                check_bytes(&name, &data),
                Verdict::Ok { checked: 0 },
                "{name}"
            );
        }
        for format in ["rar5", "rar4"] {
            for (name, data) in generated(format, "hp") {
                let v = check_bytes(&name, &data);
                assert!(matches!(v, Verdict::Unknown(_)), "{format}/{name}: {v:?}");
            }
        }
    }

    #[test]
    fn generated_sets_catch_a_flipped_byte() {
        for (format, set) in CHECKABLE {
            for (name, data) in generated(format, set) {
                let path = std::env::temp_dir().join(format!(
                    "holsdir-flip-{}-{format}-{name}",
                    std::process::id()
                ));
                std::fs::write(&path, &data).unwrap();
                let mut ranges = Vec::new();
                scan(&path, &mut ranges);
                let _ = std::fs::remove_file(&path);
                // Start, middle and end of every range that was checked.
                for range in ranges {
                    for at in [range.start, (range.start + range.end) / 2, range.end - 1] {
                        let mut d = data.clone();
                        d[at as usize] ^= 0x20;
                        let v = check_bytes(&name, &d);
                        assert!(
                            matches!(v, Verdict::Corrupt(_)),
                            "{format}/{name} byte {at}: {v:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn unsure_is_never_corrupt() {
        let d = fixture();
        // Cut off: the download's size check catches that, not this.
        assert!(matches!(
            check_bytes("short", &d[..1500]),
            Verdict::Unknown(_)
        ));
        assert!(matches!(check_bytes("tiny", &d[..5]), Verdict::Unknown(_)));
        assert!(matches!(
            check_bytes("zip", b"PK\x03\x04 not a rar"),
            Verdict::Unknown(_)
        ));
        // Encrypted headers: a type-4 block right after the signature.
        let mut enc = d[..8].to_vec();
        let body = [0x04u8, 0x00, 0x00, 0x00];
        let mut h = vec![body.len() as u8];
        h.extend_from_slice(&body);
        enc.extend_from_slice(&CRC32.checksum(&h).to_le_bytes());
        enc.extend_from_slice(&h);
        assert!(matches!(check_bytes("enc", &enc), Verdict::Unknown(m) if m.contains("encrypted")));
    }

    #[test]
    fn volume_names() {
        for yes in ["a.part01.rar", "A.RAR", "x.r00", "x.r123"] {
            assert!(is_rar_volume(yes), "{yes}");
        }
        for no in ["a.zip", "a.rar.txt", "a.r", "a.rx1", "a.sfv", "a.r1234"] {
            assert!(!is_rar_volume(no), "{no}");
        }
    }
}
