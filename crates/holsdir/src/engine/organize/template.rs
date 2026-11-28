//! Naming templates: `Series/{show}/S{season:02}/{sxe}{ - episode_title}`.
//!
//! - `{name}` is replaced by the value; `/` in the template separates folders.
//! - `{name:02}` pads a number with zeros.
//! - `{name.dots}`, `.lower`, `.upper`, `.underscores` transform the value.
//! - Characters before the name (`{ - episode_title}`, `{.hdr}`) are only written when the value
//!   isn't empty.
//!
//! Values can't create folders: `/` and characters Windows or Samba reject are replaced.
//! Leftovers of empty values (`..`, `()`, trailing ` - `) are cleaned from every folder name.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// Every placeholder, with what it holds (shown in the settings UI).
pub const PLACEHOLDERS: &[(&str, &str)] = &[
    ("title", "Movie title or show name"),
    (
        "year",
        "Release year (of the movie, or the show's first season)",
    ),
    (
        "initial",
        "First letter of the title, for A–Z folders (articles skipped)",
    ),
    ("show", "Show name (same as title for episodes)"),
    ("season", "Season number"),
    (
        "episode",
        "Episode number (the first, for multi-episode files)",
    ),
    ("sxe", "S01E02, or S01E02-E03 for multi-episode files"),
    ("episode_title", "Episode title (looked up)"),
    ("airdate", "Episode air date, YYYY-MM-DD (looked up)"),
    ("resolution", "2160p, 1080p, 720p, 576p or 480p"),
    ("hd", "UHD, HD or SD"),
    ("hdr", "DV, HDR10+, HDR10, HLG; empty for SDR"),
    ("vcodec", "Video codec: AVC, HEVC, AV1, ..."),
    ("acodec", "Audio codec: EAC3, AC3, AAC, DTS, TrueHD, ..."),
    ("channels", "Audio channels: 2.0, 5.1, 7.1"),
    ("audio", "Codec and channels: EAC3 5.1"),
    ("source", "WEB, WEBRip, BluRay, Remux, HDTV, DVD"),
    ("group", "Release group"),
    ("lang", "Language code: de, en, ..."),
    ("language", "Language name: German, English, ..."),
    ("filename", "Original file name without extension"),
    ("package", "Package name"),
];

const MODIFIERS: &[&str] = &["dots", "lower", "upper", "underscores"];

pub type Vars = BTreeMap<&'static str, String>;

struct Token<'a> {
    prefix: &'a str,
    name: &'a str,
    modifiers: Vec<&'a str>,
    pad: Option<usize>,
}

enum Part<'a> {
    Text(&'a str),
    Token(Token<'a>),
}

fn parse(template: &str) -> Result<Vec<Part<'_>>, String> {
    let mut parts = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        if open > 0 {
            parts.push(Part::Text(&rest[..open]));
        }
        let close = rest[open..]
            .find('}')
            .map(|i| open + i)
            .ok_or_else(|| format!("unclosed {{ in \"{template}\""))?;
        let inner = &rest[open + 1..close];
        let start = inner
            .find(|c: char| c.is_ascii_lowercase())
            .ok_or_else(|| format!("empty placeholder {{{inner}}}"))?;
        let (prefix, spec) = inner.split_at(start);
        let (spec, pad) = match spec.split_once(':') {
            Some((s, p)) => (
                s,
                Some(
                    p.parse()
                        .map_err(|_| format!("bad padding in {{{inner}}}"))?,
                ),
            ),
            None => (spec, None),
        };
        let mut it = spec.split('.');
        let name = it.next().unwrap_or_default();
        if !PLACEHOLDERS.iter().any(|(n, _)| *n == name) {
            return Err(format!("unknown placeholder {{{name}}}"));
        }
        let modifiers: Vec<&str> = it.collect();
        if let Some(m) = modifiers.iter().find(|m| !MODIFIERS.contains(m)) {
            return Err(format!("unknown modifier .{m} in {{{inner}}}"));
        }
        parts.push(Part::Token(Token {
            prefix,
            name,
            modifiers,
            pad,
        }));
        rest = &rest[close + 1..];
    }
    if rest.contains('}') {
        return Err(format!("stray }} in \"{template}\""));
    }
    if !rest.is_empty() {
        parts.push(Part::Text(rest));
    }
    Ok(parts)
}

pub fn validate(template: &str) -> Result<(), String> {
    if template.trim().is_empty() {
        return Err("template must not be empty".into());
    }
    parse(template).map(|_| ())
}

/// Renders a template into a path (absolute if the template starts with `/`).
pub fn render(template: &str, vars: &Vars) -> Result<PathBuf, String> {
    let mut out = String::new();
    for part in parse(template)? {
        match part {
            Part::Text(t) => out.push_str(t),
            Part::Token(t) => {
                let mut v = sanitize(vars.get(t.name).map(String::as_str).unwrap_or(""));
                if v.is_empty() {
                    continue;
                }
                if let Some(width) = t.pad {
                    v = format!("{v:0>width$}");
                }
                for m in &t.modifiers {
                    v = match *m {
                        "dots" => join_words(&v, "."),
                        "lower" => v.to_lowercase(),
                        "upper" => v.to_uppercase(),
                        _ => join_words(&v, "_"),
                    };
                }
                out.push_str(t.prefix);
                out.push_str(&v);
            }
        }
    }
    let absolute = out.starts_with('/');
    let segments: Vec<String> = out
        .split('/')
        .map(clean)
        .filter(|s| !s.is_empty())
        .collect();
    if segments.is_empty() {
        return Err(format!("\"{template}\" renders to an empty path"));
    }
    let joined = segments.join("/");
    Ok(PathBuf::from(if absolute {
        format!("/{joined}")
    } else {
        joined
    }))
}

/// Release-name style: `Nosferatu - A Symphony of Horror` → `Nosferatu.A.Symphony.of.Horror`
/// (a lone dash is dropped).
fn join_words(v: &str, sep: &str) -> String {
    v.split_whitespace()
        .filter(|w| *w != "-")
        .collect::<Vec<_>>()
        .join(sep)
}

/// A value must stay inside its folder name.
fn sanitize(v: &str) -> String {
    let v = v.replace(": ", " - ").replace([':', '/', '\\'], "-");
    v.chars()
        .filter(|c| !matches!(c, '*' | '?' | '"' | '<' | '>' | '|') && !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

/// Removes what empty values leave behind.
fn clean(segment: &str) -> String {
    let mut s = segment.replace("()", "").replace("[]", "");
    for (from, to) in [("..", "."), ("  ", " "), (". ", " "), (" .", " ")] {
        while s.contains(from) {
            s = s.replace(from, to);
        }
    }
    s.trim_matches(|c: char| c == ' ' || c == '.' || c == '-' || c == '_')
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&'static str, &str)]) -> Vars {
        pairs.iter().map(|(k, v)| (*k, v.to_string())).collect()
    }

    #[test]
    fn filebot_style_movie() {
        let v = vars(&[
            ("title", "Nosferatu"),
            ("year", "1922"),
            ("hd", "HD"),
            ("vcodec", "AVC"),
            ("audio", "EAC3 5.1"),
        ]);
        let t = "/media/Movies/{title.dots}.{year}.{hd}{.hdr.dots}.{vcodec}.{audio.dots}";
        assert_eq!(
            render(t, &v).unwrap(),
            PathBuf::from("/media/Movies/Nosferatu.1922.HD.AVC.EAC3.5.1")
        );
    }

    #[test]
    fn series_with_and_without_episode_title() {
        let t = "Series/{show}/S{season:02}/{sxe}{ - episode_title}";
        let mut v = vars(&[("show", "Bonanza"), ("season", "1"), ("sxe", "S01E01")]);
        assert_eq!(
            render(t, &v).unwrap(),
            PathBuf::from("Series/Bonanza/S01/S01E01")
        );
        v.insert("episode_title", "A Rose for Lotta / Pilot?".into());
        assert_eq!(
            render(t, &v).unwrap(),
            PathBuf::from("Series/Bonanza/S01/S01E01 - A Rose for Lotta - Pilot")
        );
    }

    #[test]
    fn empty_values_leave_no_trace() {
        let v = vars(&[("title", "Movie")]);
        assert_eq!(
            render("Movies/{title} ({year})/{title}.{year}.{resolution}", &v).unwrap(),
            PathBuf::from("Movies/Movie/Movie")
        );
    }

    #[test]
    fn dots_read_like_a_release_name() {
        let v = vars(&[
            ("title", "Nosferatu: A Symphony of Horror"),
            ("audio", "EAC3  5.1"),
        ]);
        assert_eq!(
            render("{title.dots}.{audio.dots}", &v).unwrap(),
            PathBuf::from("Nosferatu.A.Symphony.of.Horror.EAC3.5.1")
        );
        assert_eq!(
            render("{title.lower.underscores}", &v).unwrap(),
            PathBuf::from("nosferatu_a_symphony_of_horror")
        );
        assert_eq!(
            render("{title}", &v).unwrap(),
            PathBuf::from("Nosferatu - A Symphony of Horror"),
            "without a modifier the colon still becomes a dash"
        );
    }

    #[test]
    fn modifiers_and_errors() {
        let v = vars(&[("title", "Some Movie")]);
        assert_eq!(
            render("{initial}{title.lower.underscores}", &v).unwrap(),
            PathBuf::from("some_movie")
        );
        assert!(
            validate("{nope}")
                .unwrap_err()
                .contains("unknown placeholder")
        );
        assert!(
            validate("{title.shout}")
                .unwrap_err()
                .contains("unknown modifier")
        );
        assert!(validate("{title").is_err());
        assert!(render("{year}", &Vars::new()).is_err(), "empty path");
    }
}
