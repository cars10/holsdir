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
static DISC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^S\d{1,2}D\d{1,2}$").unwrap());
static TWO_DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d\d$").unwrap());
/// ` - 05` / ` - 05v2` after a fansub title: the episode, numbered without a season.
static FANSUB_EP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s-\s(\d{1,4})(?:v\d)?(?:\s|$)").unwrap());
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
    ("zh", "Chinese"),
    ("ko", "Korean"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("pt", "Portuguese"),
    ("sv", "Swedish"),
    ("da", "Danish"),
    ("no", "Norwegian"),
    ("fi", "Finnish"),
    ("cs", "Czech"),
    ("hu", "Hungarian"),
    ("hi", "Hindi"),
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
        "chinese" => "zh",
        "korean" => "ko",
        "turkish" => "tr",
        "ukrainian" => "uk",
        "portuguese" => "pt",
        "swedish" => "sv",
        "danish" => "da",
        "norwegian" => "no",
        "finnish" => "fi",
        "czech" => "cs",
        "hungarian" => "hu",
        "hindi" => "hi",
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
        "dvdrip" | "dvd" | "dvdr" | "dvd5" | "dvd9" => "DVD",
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
    "dirfix",
    "bonus",
    "3d",
    "ws",
    "pal",
    "ntsc",
    "doku",
    "anime",
    "dtsd",
    "limited",
    "festival",
];

/// Parses one name (a file stem or a directory name).
pub fn parse(name: &str) -> Release {
    let mut r = Release::default();
    // `[GRP] Show Name …`: a leading bracket is the group (fansub style), not the title.
    let mut fansub = None;
    let name = match name
        .trim_start()
        .strip_prefix('[')
        .and_then(|n| n.split_once(']'))
    {
        Some((group, rest)) if !group.trim().is_empty() => {
            r.group = Some(group.trim().to_string());
            fansub = Some(rest);
            rest
        }
        _ => name,
    };
    // shortcut: ` - 05` is read as S01E05, but long anime count episodes across seasons
    // (absolute numbering), so later seasons get the wrong number; map via TMDB episode groups
    // if that shows up in practice.
    let rewritten;
    let name = match fansub.and_then(|rest| FANSUB_EP.captures(rest)) {
        Some(c) => {
            let m = c.get(0).unwrap();
            rewritten = format!("{} S01E{} {}", &name[..m.start()], &c[1], &name[m.end()..]);
            rewritten.as_str()
        }
        None => name,
    };
    // Brackets too: `Inception (2010)` is how Plex/Jellyfin name things. A lone `-` is the
    // separator in `Show Name - S01E01`, not part of the title.
    let mut tokens: Vec<&str> = name
        .split(['.', ' ', '_', '(', ')', '[', ']'])
        .filter(|t| !t.is_empty() && *t != "-")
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

    // The first token that can't be part of a title. Disc images (`S01D02`) and daily shows or
    // sports (`2026.11.29`) end it too, but can't be looked up as a movie or an episode.
    let mut end = tokens.len();
    let mut unsortable = false;
    for (i, t) in tokens.iter().enumerate() {
        let lower = t.to_ascii_lowercase();
        let date = i > 0
            && YEAR.is_match(t)
            && tokens.get(i + 1).is_some_and(|m| TWO_DIGITS.is_match(m))
            && tokens.get(i + 2).is_some_and(|d| TWO_DIGITS.is_match(d));
        if date || DISC.is_match(t) {
            unsortable = true;
        } else if let Some(c) = EPISODE.captures(t) {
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
        } else if r.year.is_none() && YEAR.is_match(t) {
            // `Title.GERMAN.2026.DL…`: some groups put the language first.
            r.year = t.parse().ok();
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
    if r.title.is_empty() || unsortable {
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
        let r = parse("Inception (2010)");
        assert_eq!(
            (r.kind, r.title.as_str(), r.year),
            (Kind::Movie, "Inception", Some(2010))
        );
        let r = parse("Blade Runner 2049 (2017) [1080p]");
        assert_eq!(
            (r.title.as_str(), r.year),
            ("Blade Runner 2049", Some(2017))
        );
        assert_eq!(r.resolution.as_deref(), Some("1080p"));
        let r = parse("Show Name - S01E02 - Pilot");
        assert_eq!((r.kind, r.title.as_str()), (Kind::Episode, "Show Name"));
        let r = parse("[SubsPlease] Frieren - 05v2 (1080p) [ABCD1234]");
        assert_eq!(
            (r.kind, r.title.as_str(), r.season, r.episodes.as_slice()),
            (Kind::Episode, "Frieren", Some(1), &[5][..])
        );
        // Without a fansub group, ` - 12` may be part of a title: left alone.
        assert_eq!(parse("Show Name - 12").kind, Kind::Unknown);
        let r = parse("[GRP] Show Name S01E02 [1080p]");
        assert_eq!(
            (r.title.as_str(), r.group.as_deref()),
            ("Show Name", Some("GRP"))
        );
    }

    #[test]
    fn xrel_names() {
        // Tags after the year that used to end up in the title.
        for (name, title, year) in [
            (
                "The.End.of.Oak.Street.2026.CHiNESE.2160p.WEB.H265-byteFactory",
                "The End of Oak Street",
                2026,
            ),
            (
                "Raging.Bull.1980.BONUS.COMPLETE.BLURAY-FULLBRUTALiTY",
                "Raging Bull",
                1980,
            ),
            (
                "Money.from.Home.1953.3D.COMPLETE.BLURAY-UNRELiABLE",
                "Money from Home",
                1953,
            ),
            (
                "Black.Belly.Of.The.Tarantula.1971.WS.2160P.UHD.BLURAY.H265-UNDERTAKERS",
                "Black Belly Of The Tarantula",
                1971,
            ),
            (
                "Teenage.Mutant.Ninja.Turtles.1990.DIRFIX.MULTi.COMPLETE.UHD.BLURAY-MONUMENT",
                "Teenage Mutant Ninja Turtles",
                1990,
            ),
            (
                "Blades.of.the.Guardians.GERMAN.2026.DL.PAL.DVDR-Goodboy",
                "Blades of the Guardians",
                2026,
            ),
        ] {
            let r = parse(name);
            assert_eq!(
                (r.kind, r.title.as_str(), r.year),
                (Kind::Movie, title, Some(year)),
                "{name}"
            );
        }
        assert_eq!(
            parse("The.End.of.Oak.Street.2026.TURKiSH.1080p.WEB").language,
            Some("tr")
        );
        // Disc images, sports and daily shows aren't guessed at.
        for name in [
            "Mr.Benn.S01D02.COMPLETE.UHD.BLURAY-WRTB",
            "Jesus.1999.S01D01.MULTi.COMPLETE.BLURAY-FULLSiZE",
            "NHL.2026.11.29.Vancouver.Canucks.Vs.Boston.Bruins.720p.WEB.H264-NiGHTNiNJAS",
            "Watch.What.Happens.Live.2026.11.29.1080p.WEB.h264-EDITH",
        ] {
            assert_eq!(parse(name).kind, Kind::Unknown, "{name}");
        }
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
