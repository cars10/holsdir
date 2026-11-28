//! Groups file names into archive sets (multi-part RAR, split 7z/zip, single archives).

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveSet {
    /// The part 7-Zip has to be pointed at.
    pub first: String,
    /// All parts, first part included, in volume order.
    pub parts: Vec<String>,
}

static RAR_PART: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(.*)\.part(\d+)\.rar$").unwrap());
static RAR_OLD_VOL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(.*)\.r(\d{2,3})$").unwrap());
static RAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(.*)\.rar$").unwrap());
static SPLIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(.*\.(?:7z|zip|tar))\.(\d{3})$").unwrap());
static ZIP_VOL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(.*)\.z(\d{2})$").unwrap());
static ZIP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(.*)\.zip$").unwrap());
static SINGLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\.(?:7z|tar|tgz|tbz2?|txz|tar\.(?:gz|bz2|xz|zst))$").unwrap()
});

/// What kind of volume a name is: (set key, volume number, is first part).
fn classify(name: &str) -> Option<(String, u32, bool)> {
    if let Some(c) = RAR_PART.captures(name) {
        let n: u32 = c[2].parse().ok()?;
        return Some((format!("rarpart:{}", c[1].to_lowercase()), n, false));
    }
    if let Some(c) = RAR_OLD_VOL.captures(name) {
        let n: u32 = c[2].parse().ok()?;
        return Some((format!("rar:{}", c[1].to_lowercase()), n + 1, false));
    }
    if let Some(c) = RAR.captures(name) {
        return Some((format!("rar:{}", c[1].to_lowercase()), 0, true));
    }
    if let Some(c) = SPLIT.captures(name) {
        let n: u32 = c[2].parse().ok()?;
        return Some((format!("split:{}", c[1].to_lowercase()), n, n == 1));
    }
    if let Some(c) = ZIP_VOL.captures(name) {
        let n: u32 = c[2].parse().ok()?;
        return Some((format!("zip:{}", c[1].to_lowercase()), n, false));
    }
    if let Some(c) = ZIP.captures(name) {
        // The .zip is the last volume of a split zip, but 7-Zip starts from it.
        return Some((format!("zip:{}", c[1].to_lowercase()), u32::MAX, true));
    }
    if SINGLE.is_match(name) {
        return Some((format!("single:{}", name.to_lowercase()), 0, true));
    }
    None
}

/// Finds archive sets among paths (relative, `/`-separated). Sets without a usable first
/// part (e.g. only `.r00` files) are left out.
pub fn detect(paths: &[String]) -> Vec<ArchiveSet> {
    // Keyed groups in order of first appearance.
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<(u32, bool, String)>> = HashMap::new();
    for p in paths {
        let (dir, name) = p.rsplit_once('/').unwrap_or(("", p));
        if let Some((key, n, first)) = classify(name) {
            let key = format!("{}/{key}", dir.to_lowercase());
            if !groups.contains_key(&key) {
                order.push(key.clone());
            }
            groups.entry(key).or_default().push((n, first, p.clone()));
        }
    }
    order
        .into_iter()
        .filter_map(|k| groups.remove(&k).map(|v| (k, v)))
        .filter_map(|(key, mut vols)| {
            vols.sort_by_key(|(n, _, _)| *n);
            let first = if key.contains("/rarpart:") {
                // part1, part01 and part001 all sort first.
                Some(vols[0].2.clone())
            } else {
                vols.iter()
                    .find(|(_, is_first, _)| *is_first)
                    .map(|(_, _, p)| p.clone())
            }?;
            // Volume order with the first part leading.
            let mut parts: Vec<String> = vec![first.clone()];
            parts.extend(vols.into_iter().map(|(_, _, p)| p).filter(|p| *p != first));
            Some(ArchiveSet { first, parts })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn rar_parts() {
        let sets = detect(&names(&[
            "Show.part2.rar",
            "Show.part1.rar",
            "Show.part10.rar",
            "readme.txt",
        ]));
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].first, "Show.part1.rar");
        assert_eq!(
            sets[0].parts,
            ["Show.part1.rar", "Show.part2.rar", "Show.part10.rar"]
        );
    }

    #[test]
    fn old_style_rar_and_splits() {
        let sets = detect(&names(&[
            "a.r01", "a.rar", "a.r00", "b.7z.002", "b.7z.001", "c.z01", "c.zip", "d.tar.gz", "e.7z",
        ]));
        let firsts: Vec<_> = sets.iter().map(|s| s.first.as_str()).collect();
        assert_eq!(firsts, ["a.rar", "b.7z.001", "c.zip", "d.tar.gz", "e.7z"]);
        assert_eq!(sets[0].parts, ["a.rar", "a.r00", "a.r01"]);
        assert_eq!(sets[2].parts, ["c.zip", "c.z01"]);
    }

    #[test]
    fn incomplete_and_nested_dirs() {
        // Only continuation volumes: no first part, nothing to extract yet.
        assert!(detect(&names(&["x.r00", "x.r01", "y.7z.002"])).is_empty());
        let sets = detect(&names(&["sub/inner.zip", "other/inner.zip"]));
        assert_eq!(
            sets.len(),
            2,
            "same name in different folders are different sets"
        );
    }

    #[test]
    fn case_insensitive() {
        let sets = detect(&names(&["MOVIE.PART1.RAR", "movie.part2.rar"]));
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].parts.len(), 2);
    }
}
