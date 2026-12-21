//! Reads resolution, HDR and codecs from the video file itself with MediaInfo (the same
//! library FileBot uses; much smaller to ship than ffmpeg).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use tokio::process::Command;

#[derive(Debug, Clone)]
pub struct Probe {
    pub path: PathBuf,
    /// As it reports itself, for the System page.
    pub version: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct MediaInfo {
    pub resolution: Option<String>,
    pub vcodec: Option<String>,
    pub hdr: Option<String>,
    pub acodec: Option<String>,
    pub channels: Option<String>,
}

#[derive(Deserialize)]
struct Output {
    media: Option<Media>,
}

#[derive(Deserialize)]
struct Media {
    #[serde(default)]
    track: Vec<Track>,
}

/// MediaInfo reports every value as a string.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Track {
    #[serde(rename = "@type")]
    kind: String,
    #[serde(rename = "Format")]
    format: String,
    #[serde(rename = "Width")]
    width: Option<String>,
    #[serde(rename = "Height")]
    height: Option<String>,
    #[serde(rename = "HDR_Format")]
    hdr_format: Option<String>,
    #[serde(rename = "HDR_Format_Compatibility")]
    hdr_compat: Option<String>,
    transfer_characteristics: Option<String>,
    #[serde(rename = "Format_Commercial_IfAny")]
    commercial: Option<String>,
    #[serde(rename = "Format_AdditionalFeatures")]
    features: Option<String>,
    #[serde(rename = "Channels")]
    channels: Option<String>,
    #[serde(rename = "Default")]
    default: Option<String>,
}

impl Probe {
    pub fn find() -> Option<Self> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|d| d.join("mediainfo"))
            .find(|p| p.is_file())
            .map(|path| Self {
                version: crate::engine::extract::sevenzip::tool_version(&path, &["--Version"]),
                path,
            })
    }

    /// None when the file can't be read (not a video, damaged, timeout).
    pub async fn probe(&self, file: &Path) -> Option<MediaInfo> {
        let out = Command::new(&self.path)
            .arg("--Output=JSON")
            .arg(file)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let out = tokio::time::timeout(Duration::from_secs(60), out)
            .await
            .ok()?
            .ok()?;
        parse(&out.stdout)
    }
}

fn parse(json: &[u8]) -> Option<MediaInfo> {
    let tracks = serde_json::from_slice::<Output>(json).ok()?.media?.track;
    let video = tracks.iter().find(|t| t.kind == "Video")?;
    let audio = tracks
        .iter()
        .filter(|t| t.kind == "Audio")
        .max_by_key(|t| t.default.as_deref() == Some("Yes"));
    let num = |v: &Option<String>| {
        v.as_deref()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0)
    };
    Some(MediaInfo {
        resolution: resolution(num(&video.width), num(&video.height)),
        vcodec: Some(
            match video.format.as_str() {
                "MPEG-4 Visual" => "XviD",
                "MPEG Video" => "MPEG2",
                other => other,
            }
            .to_string(),
        ),
        hdr: hdr(video),
        acodec: audio.map(acodec),
        channels: audio.map(|a| channels(num(&a.channels))),
    })
}

/// By width as well as height: a 1920x800 scope movie is still 1080p.
fn resolution(w: u32, h: u32) -> Option<String> {
    let r = if w >= 3200 || h >= 1800 {
        "2160p"
    } else if w >= 1600 || h >= 900 {
        "1080p"
    } else if w >= 1100 || h >= 650 {
        "720p"
    } else if h >= 540 {
        "576p"
    } else if h > 0 {
        "480p"
    } else {
        return None;
    };
    Some(r.into())
}

fn hdr(v: &Track) -> Option<String> {
    let all = format!(
        "{} {}",
        v.hdr_format.as_deref().unwrap_or(""),
        v.hdr_compat.as_deref().unwrap_or("")
    );
    let transfer = v.transfer_characteristics.as_deref();
    let base = if all.contains("HDR10+") || all.contains("2094 App 4") {
        Some("HDR10+")
    } else if all.contains("HDR10") || all.contains("2086") || transfer == Some("PQ") {
        Some("HDR10")
    } else if transfer == Some("HLG") {
        Some("HLG")
    } else {
        None
    };
    match (all.contains("Dolby Vision"), base) {
        (true, Some(b)) => Some(format!("DV {b}")),
        (true, None) => Some("DV".into()),
        (false, b) => b.map(Into::into),
    }
}

fn acodec(a: &Track) -> String {
    let commercial = a.commercial.as_deref().unwrap_or("");
    let features = a.features.as_deref().unwrap_or("");
    let atmos = commercial.contains("Atmos") || features.contains("JOC");
    let name = match a.format.as_str() {
        "E-AC-3" => "EAC3",
        "AC-3" => "AC3",
        "DTS" if commercial.contains("Master Audio") || features.contains("XLL") => "DTS-HD MA",
        "MLP FBA" => "TrueHD",
        "MPEG Audio" => "MP3",
        other => other,
    };
    if atmos {
        format!("{name} Atmos")
    } else {
        name.to_string()
    }
}

fn channels(n: u32) -> String {
    match n {
        1 => "1.0".into(),
        2 => "2.0".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        n => format!("{n}ch"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mediainfo_output() {
        let json = br#"{"media":{"track":[
            {"@type":"General","Format":"Matroska"},
            {"@type":"Video","Format":"HEVC","Width":"3840","Height":"1600",
             "HDR_Format":"Dolby Vision / SMPTE ST 2086","HDR_Format_Compatibility":"Blu-ray / HDR10"},
            {"@type":"Audio","Format":"AAC","Channels":"2","Default":"No"},
            {"@type":"Audio","Format":"E-AC-3","Format_Commercial_IfAny":"Dolby Digital Plus with Dolby Atmos",
             "Channels":"6","Default":"Yes"}
        ]}}"#;
        assert_eq!(
            parse(json).unwrap(),
            MediaInfo {
                resolution: Some("2160p".into()),
                vcodec: Some("HEVC".into()),
                hdr: Some("DV HDR10".into()),
                acodec: Some("EAC3 Atmos".into()),
                channels: Some("5.1".into()),
            }
        );
    }

    #[test]
    fn scope_movie_no_audio_and_unreadable() {
        let json = br#"{"media":{"track":[{"@type":"Video","Format":"AVC","Width":"1920","Height":"800"}]}}"#;
        let m = parse(json).unwrap();
        assert_eq!(m.resolution.as_deref(), Some("1080p"));
        assert_eq!((m.hdr, m.acodec), (None, None));
        assert!(
            parse(br#"{"media":null}"#).is_none(),
            "missing or unreadable file"
        );
        assert!(
            parse(br#"{"media":{"track":[{"@type":"Audio","Format":"MPEG Audio"}]}}"#).is_none()
        );
    }

    #[tokio::test]
    async fn probes_a_real_file() {
        let (Some(probe), Ok(true)) = (
            Probe::find(),
            std::process::Command::new("ffmpeg")
                .arg("-version")
                .output()
                .map(|o| o.status.success()),
        ) else {
            eprintln!("skipping: mediainfo or ffmpeg (to make a test video) not found");
            return;
        };
        let dir = std::env::temp_dir().join(format!("holsdir-probe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clip.mkv");
        let ok = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=1280x720:duration=1",
            ])
            .args([
                "-f",
                "lavfi",
                "-i",
                "sine=duration=1",
                "-ac",
                "6",
                "-c:a",
                "eac3",
                "-shortest",
            ])
            .arg(&file)
            .status()
            .unwrap();
        assert!(ok.success());
        let m = probe.probe(&file).await.unwrap();
        assert_eq!(m.resolution.as_deref(), Some("720p"));
        assert_eq!(m.acodec.as_deref(), Some("EAC3"));
        assert_eq!(m.channels.as_deref(), Some("5.1"));
        assert!(probe.probe(&dir.join("missing.mkv")).await.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
