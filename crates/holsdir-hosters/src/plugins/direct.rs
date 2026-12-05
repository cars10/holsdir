//! Plain http(s) links on any server: the catch-all for links no other plugin handles.

use async_trait::async_trait;
use reqwest::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use reqwest::{Method, StatusCode};

use crate::{
    AccountInfo, Credentials, Ctx, DirectLink, FileInfo, HostError, HostResult, Hoster, Limits,
    ServiceInfo, disposition_filename,
};

const MAX_REDIRECTS: usize = 5;

pub struct Direct;

#[async_trait]
impl Hoster for Direct {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: "direct",
            name: "Direct HTTP",
            site: None,
            login_label: None,
            secret_label: "",
            secret_help: None,
            supports_free: true,
        }
    }

    fn matches(&self, url: &str) -> bool {
        url.starts_with("http://") || url.starts_with("https://")
    }

    fn limits(&self, _premium: bool) -> Limits {
        Limits {
            max_parallel: 0,
            max_conns: 0,
        }
    }

    async fn check(&self, ctx: &Ctx, urls: &[String]) -> Vec<HostResult<FileInfo>> {
        let mut out = Vec::with_capacity(urls.len());
        for url in urls {
            out.push(check_one(ctx, url).await);
        }
        out
    }

    async fn account_info(&self, _ctx: &Ctx, _creds: &Credentials) -> HostResult<AccountInfo> {
        Err(HostError::AuthFailed(
            "direct links don't use accounts".into(),
        ))
    }

    async fn resolve(
        &self,
        _ctx: &Ctx,
        url: &str,
        _c: Option<&Credentials>,
        _p: Option<&str>,
    ) -> HostResult<DirectLink> {
        Ok(DirectLink::new(url, 0))
    }
}

/// Online state, name and size from the server's headers. HEAD first; when the server refuses it
/// (405, or a signed URL that is only valid for GET), a GET for the first byte like the engine's
/// probe.
async fn check_one(ctx: &Ctx, url: &str) -> HostResult<FileInfo> {
    let res = match request(ctx, Method::HEAD, url).await? {
        r if r.status().is_success() || gone(r.status()) => r,
        _ => request(ctx, Method::GET, url).await?,
    };
    let status = res.status();
    if gone(status) {
        return Ok(FileInfo {
            online: Some(false),
            ..Default::default()
        });
    }
    if !status.is_success() {
        return Err(HostError::Temporary(format!("HTTP {status}")));
    }
    let header = |name| res.headers().get(name).and_then(|v| v.to_str().ok());
    let size = match status {
        // Content-Range: bytes 0-0/12345
        StatusCode::PARTIAL_CONTENT => {
            header(CONTENT_RANGE).and_then(|v| v.rsplit('/').next()?.parse().ok())
        }
        _ => header(CONTENT_LENGTH).and_then(|v| v.parse().ok()),
    };
    Ok(FileInfo {
        name: header(CONTENT_DISPOSITION).and_then(disposition_filename),
        // Some servers answer HEAD with a length of 0 for content they generate.
        size: size.filter(|&s| s > 0),
        online: Some(true),
        md5: None,
    })
}

fn gone(status: StatusCode) -> bool {
    status == StatusCode::NOT_FOUND || status == StatusCode::GONE
}

/// Follows redirects itself: the shared client doesn't, the plugins need to see them.
async fn request(ctx: &Ctx, method: Method, url: &str) -> HostResult<reqwest::Response> {
    let bad_url = |e: url::ParseError| HostError::Temporary(format!("bad link: {e}"));
    let mut url = url::Url::parse(url).map_err(bad_url)?;
    for _ in 0..=MAX_REDIRECTS {
        let mut req = ctx.client.request(method.clone(), url.clone());
        if method == Method::GET {
            req = req.header(RANGE, "bytes=0-0");
        }
        let res = req.send().await?;
        match super::location(&res) {
            Some(next) => url = url.join(&next).map_err(bad_url)?,
            None => return Ok(res),
        }
    }
    Err(HostError::Temporary("too many redirects".into()))
}
