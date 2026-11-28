//! HTTP client, the initial probe request, and file name handling.

use std::time::Duration;

use reqwest::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use reqwest::{Client, StatusCode};
use url::Url;

use crate::engine::error::DlError;

pub fn client() -> Client {
    Client::builder()
        // HTTP/1.1 only: each chunk gets its own connection, which is what hosters expect.
        .http1_only()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .user_agent(concat!("holsdir/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("http client")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    pub size: Option<u64>,
    pub ranges: bool,
    pub filename: Option<String>,
}

/// Asks for the first byte to learn size, range support and the server's file name.
pub async fn probe(
    client: &Client,
    url: &str,
    headers: &[(String, String)],
) -> Result<Probe, DlError> {
    let req = headers
        .iter()
        .fold(client.get(url), |r, (k, v)| r.header(k, v));
    let res = req.header(RANGE, "bytes=0-0").send().await?;
    let status = res.status();
    if !status.is_success() {
        return Err(DlError::from_status(status));
    }
    let headers = res.headers();
    let filename = headers
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(disposition_filename);
    let (size, ranges) = if status == StatusCode::PARTIAL_CONTENT {
        // Content-Range: bytes 0-0/12345
        let total = headers
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit('/').next())
            .and_then(|t| t.parse().ok());
        (total, total.is_some())
    } else {
        let len = headers
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());
        (len, false)
    };
    Ok(Probe {
        size,
        ranges,
        filename,
    })
}

/// Extracts the file name from a Content-Disposition header (RFC 6266, incl. `filename*`).
pub fn disposition_filename(header: &str) -> Option<String> {
    let mut plain = None;
    for part in header.split(';').map(str::trim) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "filename*" => {
                // UTF-8''name%20here
                let encoded = value.splitn(3, '\'').nth(2)?;
                let decoded = percent_encoding::percent_decode_str(encoded)
                    .decode_utf8()
                    .ok()?;
                return Some(decoded.into_owned()).filter(|s| !s.is_empty());
            }
            "filename" => plain = Some(value.trim().trim_matches('"').to_string()),
            _ => {}
        }
    }
    plain.filter(|s| !s.is_empty())
}

/// The last path segment of the URL, percent-decoded.
pub fn url_filename(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    let last = url.path_segments()?.rev().find(|s| !s.is_empty())?;
    let decoded = percent_encoding::percent_decode_str(last)
        .decode_utf8()
        .ok()?;
    Some(decoded.into_owned())
}

/// Makes a name safe as a single path component on Linux, macOS and Windows shares.
pub fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let mut out: String = trimmed.chars().take(200).collect();
    if out.is_empty() {
        out = "download".into();
    }
    out
}

pub fn host_of(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches("www.").to_string())
        })
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposition() {
        assert_eq!(
            disposition_filename(r#"attachment; filename="a b.rar""#).as_deref(),
            Some("a b.rar")
        );
        assert_eq!(
            disposition_filename(r#"attachment; filename="x"; filename*=UTF-8''%C3%A4%20b.zip"#)
                .as_deref(),
            Some("ä b.zip")
        );
        assert_eq!(disposition_filename("inline"), None);
    }

    #[test]
    fn names() {
        assert_eq!(
            url_filename("https://h.com/f/abc/My%20File.part1.rar?x=1").as_deref(),
            Some("My File.part1.rar")
        );
        assert_eq!(url_filename("https://h.com/").as_deref(), None);
        assert_eq!(sanitize("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(sanitize(" .. "), "download");
        assert_eq!(sanitize("a:b?c"), "a_b_c");
        assert_eq!(
            host_of("https://www.Rapidgator.net/file/x"),
            "rapidgator.net"
        );
    }
}
