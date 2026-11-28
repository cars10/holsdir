//! Scene release names: `Show.Name.S02E01.German.DL.720p.WEB.h264-GRP`,
//! `Movie.Title.2026.German.DL.1080p.BluRay.x264-GRP`.
//!
//! The title is everything before the first marker (episode, year, or a known tag);
//! the tags after it give language and quality when the file itself can't be probed.

use std::sync::LazyLock;

use regex::Regex;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Release {
    pub kind: Kind,
    /// Movie title or show name, words separated by spaces.
    pub title: String,
    pub year: Option<u32>,
    pub season: Option<u32>,
    /// One entry per episode; multi-episode files have several.
    pub episodes: Vec<u32>,
    /// ISO 639-1 code from a language tag (`German` → `de`).
    pub language: Option<&'static str>,
    pub resolution: Option<String>,
    pub source: Option<String>,
    pub vcodec: Option<String>,
    pub hdr: Option<String>,
    pub acodec: Option<String>,
    pub channels: Option<String>,
    pub group: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Unknown,
    Movie,
    Episode,
}

static EPISODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^S(\d{1,2})((?:-?E\d{1,3})+)$").unwrap());
static SEASON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^S(\d{1,2})$").unwrap());
static EPISODE_X: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(\d{1,2})x(\d{2,3})$").unwrap());
static EPISODE_NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)E(\d{1,3})").unwrap());
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(19\d\d|20\d\d)$").unwrap());
static RESOLUTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(2160|1080|720|576|480)[pi]$").unwrap());
static AUDIO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(ddp|dd\+|dd|eac3|ac3|aac|dts|dtshd|truehd|flac|opus|mp3)(\d)?$").unwrap()
});

pub const LANGUAGES: &[(&str, &str)] = &[
    ("de", "German"),
    ("en", "English"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("it", "Italian"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("ru", "Russian"),
    ("ja", "Japanese"),
];

fn language(token: &str) -> Option<&'static str> {
    Some(match token {
        "german" | "deutsch" | "ger" => "de",
        "english" | "eng" => "en",
        "french" | "truefrench" | "vff" => "fr",
        "spanish" | "castellano" => "es",
        "italian" | "ita" => "it",
        "dutch" | "flemish" => "nl",
        "polish" => "pl",
        "russian" => "ru",
        "japanese" => "ja",
        _ => return None,
    })
}

fn source(token: &str) -> Option<&'static str> {
    Some(match token {
        "web" | "web-dl" | "webdl" => "WEB",
        "webrip" | "web-rip" => "WEBRip",
        "bluray" | "blu-ray" | "bdrip" | "brrip" | "bd" => "BluRay",
        "remux" => "Remux",
        "hdtv" => "HDTV",
        "dvdrip" | "dvd" | "dvdr" => "DVD",
        "hdrip" => "HDRip",
        _ => return None,
    })
}

fn vcodec(token: &str) -> Option<&'static str> {
    Some(match token {
        "x264" | "h264" | "h.264" | "avc" => "AVC",
        "x265" | "h265" | "h.265" | "hevc" => "HEVC",
        "av1" => "AV1",
        "xvid" | "divx" => "XviD",
        "vp9" => "VP9",
        _ => return None,
    })
}

fn hdr(token: &str) -> Option<&'static str> {
    Some(match token {
        "hdr" | "hdr10" => "HDR10",
        "hdr10plus" | "hdr10+" => "HDR10+",
        "dv" | "dovi" | "dolbyvision" => "DV",
        "hlg" => "HLG",
        _ => return None,
    })
}

pub fn acodec_name(raw: &str) -> &'static str {
    match raw {
        "ddp" | "dd+" | "eac3" => "EAC3",
        "dd" | "ac3" => "AC3",
        "aac" => "AAC",
        "dts" => "DTS",
        "dtshd" => "DTS-HD",
        "truehd" => "TrueHD",
        "flac" => "FLAC",
        "opus" => "Opus",
        _ => "MP3",
    }
}

/// Tags that end the title but say nothing we keep.
const OTHER_TAGS: &[&str] = &[
    "dl",
    "dual",
    "multi",
    "ml",
    "md",
    "ld",
    "ac3d",
    "dubbed",
    "subbed",
    "proper",
    "repack",
    "rerip",
    "internal",
    "complete",
    "extended",
    "unrated",
    "uncut",
    "remastered",
    "directors",
    "dc",
    "theatrical",
    "imax",
    "uhd",
    "4k",
    "amzn",
    "nf",
    "dsnp",
    "atvp",
    "hmax",
    "pmtp",
    "atmos",
    "10bit",
    "8bit",
    "sdr",
    "custom",
    "read.nfo",
    "nfofix",
    "limited",
    "festival",
];

/// Parses one name (a file stem or a directory name).
pub fn parse(name: &str) -> Release {
    let mut r = Release::default();
    let mut tokens: Vec<&str> = name
        .split(['.', ' ', '_'])
        .filter(|t| !t.is_empty())
        .collect();
    // `x264-GRP` → codec token + group.
    if let Some(last) = tokens.last().copied()
        && let Some((head, group)) = last.split_once('-')
        && !head.is_empty()
        && !group.is_empty()
        && tokens.len() > 1
        && !matches!(head.to_ascii_lowercase().as_str(), "web" | "blu")
    {
        r.group = Some(group.to_string());
        *tokens.last_mut().unwrap() = head;
    }

    // The first token that can't be part of a title.
    let mut end = tokens.len();
    for (i, t) in tokens.iter().enumerate() {
        let lower = t.to_ascii_lowercase();
        if let Some(c) = EPISODE.captures(t) {
            r.kind = Kind::Episode;
            r.season = c[1].parse().ok();
            r.episodes = EPISODE_NUM
                .captures_iter(&c[2])
                .filter_map(|m| m[1].parse().ok())
                .collect();
        } else if let Some(c) = SEASON.captures(t) {
            r.season = c[1].parse().ok();
        } else if let Some(c) = EPISODE_X.captures(t) {
            r.kind = Kind::Episode;
            r.season = c[1].parse().ok();
            r.episodes = vec![c[2].parse().unwrap_or(0)];
        } else if i == 0 || !is_tag(&lower) {
            continue;
        }
        end = i;
        break;
    }
    // A year right before the first marker belongs to the release (`Title.2026`), unless it is
    // the whole title (`1917.2019` → title 1917, year 2019).
    let mut title_end = end;
    if let Some(i) = (1..end).rev().find(|&i| YEAR.is_match(tokens[i]))
        && (i + 1..end).all(|j| YEAR.is_match(tokens[j]))
    {
        r.year = tokens[i].parse().ok();
        title_end = i;
    }
    r.title = tokens[..title_end].join(" ");

    for (i, t) in tokens.iter().enumerate().skip(end) {
        let lower = t.to_ascii_lowercase();
        if let Some(l) = language(&lower) {
            r.language.get_or_insert(l);
        } else if let Some(c) = RESOLUTION.captures(t) {
            r.resolution = Some(format!("{}p", &c[1]));
        } else if let Some(s) = source(&lower) {
            r.source.get_or_insert(s.into());
        } else if let Some(v) = vcodec(&lower) {
            r.vcodec = Some(v.into());
        } else if lower == "h"
            && let Some(v) = tokens.get(i + 1).and_then(|n| vcodec(&format!("h{n}")))
        {
            r.vcodec = Some(v.into());
        } else if let Some(h) = hdr(&lower) {
            // `DV.HDR` → "DV HDR10": players fall back to the second format.
            match &mut r.hdr {
                Some(all) if !all.split(' ').any(|x| x == h) => *all = format!("{all} {h}"),
                Some(_) => {}
                None => r.hdr = Some(h.into()),
            }
        } else if let Some(c) = AUDIO.captures(&lower) {
            r.acodec = Some(acodec_name(&c[1]).into());
            // `DDP5.1` is split into `DDP5` and `1`.
            if let Some(main) = c.get(2) {
                let lfe = tokens.get(i + 1).filter(|n| n.len() == 1).unwrap_or(&"0");
                r.channels = Some(format!("{}.{lfe}", main.as_str()));
            }
        }
    }
    if r.kind == Kind::Unknown && !r.title.is_empty() && (r.year.is_some() || end < tokens.len()) {
        r.kind = Kind::Movie;
    }
    if r.title.is_empty() {
        r.kind = Kind::Unknown;
    }
    r
}

fn is_tag(lower: &str) -> bool {
    language(lower).is_some()
        || RESOLUTION.is_match(lower)
        || source(lower).is_some()
        || vcodec(lower).is_some()
        || hdr(lower).is_some()
        || AUDIO.is_match(lower)
        || OTHER_TAGS.contains(&lower)
}

/// Picks the most informative of several names for the same file (its own stem, its folders,
/// the package name) and fills gaps from the others.
pub fn best(names: &[&str]) -> Release {
    let parsed: Vec<Release> = names.iter().map(|n| parse(n)).collect();
    let rank = |r: &Release| match r.kind {
        Kind::Episode => 2,
        Kind::Movie if r.year.is_some() => 1,
        _ => 0,
    };
    let Some(best) = parsed.iter().max_by_key(|r| rank(r)).cloned() else {
        return Release::default();
    };
    // max_by_key keeps the last maximum; prefer the first (the file's own name).
    let mut best = parsed
        .iter()
        .find(|r| rank(r) == rank(&best))
        .cloned()
        .unwrap_or(best);
    // Scene files are often named `group-title.year...` in lower case; a folder or the package
    // for the same release (same year or season) carries the clean title. Only a title the
    // file's title ends with is taken, so words are dropped, never added.
    let words = |t: &str| {
        t.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect::<Vec<_>>()
    };
    let mine = words(&best.title);
    let same_release = |o: &Release| match best.kind {
        Kind::Movie => o.year.is_some() && o.year == best.year,
        Kind::Episode => o.season.is_some() && o.season == best.season,
        Kind::Unknown => false,
    };
    if let Some(clean) = parsed.iter().find(|o| {
        let theirs = words(&o.title);
        same_release(o) && !theirs.is_empty() && o.title != best.title && mine.ends_with(&theirs)
    }) {
        best.title = clean.title.clone();
    }
    for other in &parsed {
        best.language = best.language.or(other.language);
        best.year = best.year.or(other.year);
        macro_rules! fill {
            ($($f:ident),*) => { $( if best.$f.is_none() { best.$f = other.$f.clone(); } )* };
        }
        fill!(resolution, source, vcodec, hdr, acodec, channels, group);
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episode() {
        let r = parse("Bonanza.S01E01.German.DL.720p.WEB.h264-GRP");
        assert_eq!(r.kind, Kind::Episode);
        assert_eq!(r.title, "Bonanza");
        assert_eq!((r.season, r.episodes.as_slice()), (Some(1), &[1][..]));
        assert_eq!(r.language, Some("de"));
        assert_eq!(r.resolution.as_deref(), Some("720p"));
        assert_eq!(r.source.as_deref(), Some("WEB"));
        assert_eq!(r.vcodec.as_deref(), Some("AVC"));
        assert_eq!(r.group.as_deref(), Some("GRP"));
    }

    #[test]
    fn movie() {
        let r = parse("Nosferatu.1922.German.1080p.BluRay.x264-GRP");
        assert_eq!(r.kind, Kind::Movie);
        assert_eq!((r.title.as_str(), r.year), ("Nosferatu", Some(1922)));
        assert_eq!(r.resolution.as_deref(), Some("1080p"));
    }

    #[test]
    fn audio_hdr_and_multi_episode() {
        let r = parse("Show.Name.S01E01E02.2160p.WEB-DL.DDP5.1.Atmos.DV.HDR.H.265-GRP");
        assert_eq!(r.episodes, [1, 2]);
        assert_eq!(r.title, "Show Name");
        assert_eq!(r.acodec.as_deref(), Some("EAC3"));
        assert_eq!(r.channels.as_deref(), Some("5.1"));
        assert_eq!(r.hdr.as_deref(), Some("DV HDR10"));
        assert_eq!(r.vcodec.as_deref(), Some("HEVC"));
        assert_eq!(r.source.as_deref(), Some("WEB"));
        assert_eq!(r.language, None);
    }

    #[test]
    fn years_in_titles() {
        let r = parse("1917.2019.German.1080p.BluRay.x264-GRP");
        assert_eq!((r.title.as_str(), r.year), ("1917", Some(2019)));
        let r = parse("Blade.Runner.2049.2017.1080p.BluRay.x264-GRP");
        assert_eq!(
            (r.title.as_str(), r.year),
            ("Blade Runner 2049", Some(2017))
        );
        let r = parse("Doctor.Who.2005.S01E01.720p.HDTV.x264-GRP");
        assert_eq!(r.kind, Kind::Episode);
        assert_eq!((r.title.as_str(), r.year), ("Doctor Who", Some(2005)));
        let r = parse("2012.2009.German.DL.1080p.BluRay.x264-GRP");
        assert_eq!((r.title.as_str(), r.year), ("2012", Some(2009)));
    }

    #[test]
    fn other_formats() {
        let r = parse("show name 3x07 720p");
        assert_eq!(
            (r.kind, r.season, r.episodes.as_slice()),
            (Kind::Episode, Some(3), &[7][..])
        );
        assert_eq!(r.title, "show name");
        let r = parse("Some_Movie_2011_720p_BluRay");
        assert_eq!((r.title.as_str(), r.year), ("Some Movie", Some(2011)));
    }

    #[test]
    fn unknown() {
        assert_eq!(parse("a461ddf036116c25").kind, Kind::Unknown);
        assert_eq!(parse("S01E01").kind, Kind::Unknown, "no title");
        assert_eq!(parse("holiday video").kind, Kind::Unknown);
    }

    #[test]
    fn group_prefixed_file_names_take_the_folder_title() {
        // The real layout of a release archive: folder, then a scene-named file.
        let r = best(&[
            "grp-the.kid.1921.web.1080p",
            "The.Kid.1921.German.DL.1080p.WEB.x264-GRP",
            "The.Kid.1921.German.DL.1080p.WEB.x264-GRP-ddownload",
        ]);
        assert_eq!(
            (r.kind, r.title.as_str(), r.year),
            (Kind::Movie, "The Kid", Some(1921))
        );
        let r = best(&[
            "grp-bonanza.s01e02.720p",
            "Bonanza.S01.German.DL.720p.WEB.x264-GRP",
        ]);
        assert_eq!(
            (r.title.as_str(), r.episodes.as_slice()),
            ("Bonanza", &[2][..])
        );
        // Lower case alone is fixed too; a different release (year) is left alone.
        assert_eq!(
            best(&["nosferatu.1922.1080p", "Nosferatu.1922.German.1080p"]).title,
            "Nosferatu"
        );
        assert_eq!(
            best(&["remake-nosferatu.2024.1080p", "Nosferatu.1922.German"]).title,
            "remake-nosferatu"
        );
        // Hyphenated titles keep all their words.
        assert_eq!(
            best(&["Spider-Man.2002.1080p", "Spider-Man.2002.German"]).title,
            "Spider-Man"
        );
    }

    #[test]
    fn best_fills_gaps_from_other_names() {
        // Obfuscated file inside a well-named package.
        let r = best(&[
            "a461ddf036116c25",
            "Nosferatu.1922.German.1080p.BluRay.x264-GRP",
        ]);
        assert_eq!((r.kind, r.title.as_str()), (Kind::Movie, "Nosferatu"));
        // Episode file without tags inside a tagged package.
        let pack = parse("Show.S01.German.DL.720p.WEB.x264-GRP");
        assert_eq!((pack.title.as_str(), pack.season), ("Show", Some(1)));
        let r = best(&["show.s01e02", "Show.S01.German.DL.720p.WEB.x264-GRP"]);
        assert_eq!((r.kind, r.episodes.as_slice()), (Kind::Episode, &[2][..]));
        assert_eq!(r.language, Some("de"));
        assert_eq!(r.resolution.as_deref(), Some("720p"));
    }
}
