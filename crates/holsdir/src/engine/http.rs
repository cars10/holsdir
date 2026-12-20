//! HTTP client, the initial probe request, and file name handling.

use std::time::Duration;

use reqwest::header::{
    CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, HeaderMap, RANGE,
};
use reqwest::{Client, StatusCode};
use url::Url;

use crate::engine::error::DlError;
pub use holsdir_hosters::disposition_filename;

pub const PAGE_INSTEAD: &str = "the server sent a web page instead of the file";
pub const EMPTY_FILE: &str = "the hoster sent an empty file (0 bytes)";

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
    /// The answer is a web page, not something sent as a file.
    pub page: bool,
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
    // Not even a first byte to send.
    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        return Err(DlError::Temporary(EMPTY_FILE.into()));
    }
    if !status.is_success() {
        return Err(DlError::from_status(status));
    }
    let headers = res.headers();
    let filename = headers
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(disposition_filename);
    let page = is_page(headers);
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
        page,
    })
}

/// Whether the answer is a web page, not something sent as a file.
pub fn is_page(headers: &HeaderMap) -> bool {
    let named = headers
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(disposition_filename)
        .is_some();
    !named
        && headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/html"))
}

/// Whether a web page is a plausible download under this name: `index.html`, `show.php`, or no
/// extension at all. For `movie.part3.rar` it's an error page.
pub fn may_be_page(name: &str) -> bool {
    match name.rsplit_once('.') {
        Some((_, ext)) => ["html", "htm", "xhtml", "php", "asp", "aspx", "jsp"]
            .contains(&ext.to_ascii_lowercase().as_str()),
        None => true,
    }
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
    // Dots and spaces together: trimmed one after the other, ". .. ." would end up as "..".
    let trimmed = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let mut out: String = trimmed.chars().take(200).collect();
    if out.is_empty() {
        out = "download".into();
    }
    out
}

pub fn host_of(url: &str) -> String {
    holsdir_hosters::domain_of(url).unwrap_or_else(|| "unknown".into())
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
        assert_eq!(sanitize(". .. ."), "download");
        assert_eq!(sanitize(". .trash"), "trash");
        assert_eq!(sanitize("a:b?c"), "a_b_c");
        assert_eq!(
            host_of("https://www.Rapidgator.net/file/x"),
            "rapidgator.net"
        );
    }
}
