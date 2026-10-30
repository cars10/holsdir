//! DDownload (XFileSharing site): premium via website login cookies. Free mode needs a
//! captcha (unsupported). One connection per file, per the site's limits.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use async_trait::async_trait;
use regex::Regex;

use crate::{
    AccountInfo, Credentials, Ctx, DirectLink, FileInfo, HostError, HostResult, Hoster, Limits,
    ServiceInfo, ServiceKind, html,
};

static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^https?://(?:www\.)?(?:ddownload\.com|ddl\.to)/([a-z0-9]{12})(?:[/?#].*)?$")
        .unwrap()
});
static DIRECT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)href="(https?://[a-z0-9.-]+(?::\d+)?/d/[^"]+)""#).unwrap());
static EXPIRES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)Premium(?:\s+account)?\s+expire.*?(\d{1,2}\s+[A-Za-z]+\s+\d{4})").unwrap()
});
static SIZE_CELL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)>\s*([\d.,]+\s*[KMGT]?B)\s*<").unwrap());

pub struct Ddownload {
    web: String,
    /// Login cookies per account id.
    sessions: Mutex<HashMap<String, String>>,
}

impl Default for Ddownload {
    fn default() -> Self {
        Self::with_base("https://ddownload.com")
    }
}

impl Ddownload {
    pub fn with_base(web: &str) -> Self {
        Self {
            web: web.trim_end_matches('/').into(),
            sessions: Mutex::default(),
        }
    }

    fn file_id(url: &str) -> Option<String> {
        LINK.captures(url).map(|c| c[1].to_ascii_lowercase())
    }

    async fn login(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<String> {
        let res = ctx
            .client
            .post(format!("{}/", self.web))
            .form(&[
                ("op", "login"),
                ("login", &creds.login),
                ("password", &creds.secret),
                ("redirect", ""),
            ])
            .send()
            .await?;
        let cookies: Vec<String> = res
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok()?.split(';').next().map(String::from))
            .filter(|c| c.starts_with("xfss=") || c.starts_with("login="))
            .collect();
        if !cookies
            .iter()
            .any(|c| c.starts_with("xfss=") && c.len() > 5)
        {
            return Err(HostError::AuthFailed("wrong username or password".into()));
        }
        let cookie = cookies.join("; ");
        self.sessions
            .lock()
            .unwrap()
            .insert(creds.account_id.clone(), cookie.clone());
        Ok(cookie)
    }

    async fn session(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<String> {
        let cached = self
            .sessions
            .lock()
            .unwrap()
            .get(&creds.account_id)
            .cloned();
        match cached {
            Some(c) => Ok(c),
            None => self.login(ctx, creds).await,
        }
    }

    async fn try_resolve(
        &self,
        ctx: &Ctx,
        id: &str,
        cookie: &str,
    ) -> HostResult<Option<DirectLink>> {
        let page_url = format!("{}/{id}", self.web);
        let res = ctx
            .client
            .get(&page_url)
            .header("Cookie", cookie)
            .send()
            .await?;
        if let Some(loc) = location(&res) {
            return Ok(Some(direct(loc, cookie)));
        }
        let page = res.text().await?;
        page_errors(&page)?;
        let Some(form) = html::forms(&page)
            .into_iter()
            .find(|f| f.inputs.get("op").is_some_and(|op| op == "download2"))
        else {
            // No form: either the session is gone (login page) or the layout changed.
            if page.contains("op=login") || page.contains("name=\"password\"") {
                return Ok(None);
            }
            return Err(HostError::PluginBroken(
                "ddownload: download form not found".into(),
            ));
        };
        let res = ctx
            .client
            .post(&page_url)
            .header("Cookie", cookie)
            .form(&form.inputs)
            .send()
            .await?;
        if let Some(loc) = location(&res) {
            return Ok(Some(direct(loc, cookie)));
        }
        let body = res.text().await?;
        page_errors(&body)?;
        DIRECT
            .captures(&body)
            .map(|c| Some(direct(html::decode_entities(&c[1]), cookie)))
            .ok_or_else(|| HostError::PluginBroken("ddownload: direct link not found".into()))
    }
}

fn location(res: &reqwest::Response) -> Option<String> {
    res.status()
        .is_redirection()
        .then(|| {
            res.headers()
                .get("location")?
                .to_str()
                .ok()
                .map(String::from)
        })
        .flatten()
}

fn direct(url: String, cookie: &str) -> DirectLink {
    let mut d = DirectLink::new(url, 1);
    d.headers.push(("Cookie".into(), cookie.into()));
    d
}

fn page_errors(page: &str) -> HostResult<()> {
    let lower = page.to_ascii_lowercase();
    if lower.contains("file not found")
        || lower.contains("file was deleted")
        || lower.contains("no such file")
    {
        return Err(HostError::Offline);
    }
    if lower.contains("reached the download-limit")
        || lower.contains("you have reached the download limit")
    {
        return Err(HostError::QuotaExceeded);
    }
    if lower.contains("captcha") && !lower.contains("premium") {
        return Err(HostError::CaptchaRequired);
    }
    Ok(())
}

#[async_trait]
impl Hoster for Ddownload {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: "ddownload",
            name: "DDownload",
            kind: ServiceKind::Hoster,
            login_label: Some("Username"),
            secret_label: "Password",
            secret_help: None,
            supports_free: false,
        }
    }

    fn matches(&self, url: &str) -> bool {
        LINK.is_match(url)
    }

    fn normalize(&self, url: &str) -> String {
        Self::file_id(url)
            .map(|id| format!("https://ddownload.com/{id}"))
            .unwrap_or_else(|| url.into())
    }

    fn limits(&self, _premium: bool) -> Limits {
        Limits {
            max_parallel: 10,
            max_conns: 1,
        }
    }

    async fn check(&self, ctx: &Ctx, urls: &[String]) -> Vec<HostResult<FileInfo>> {
        let list = urls
            .iter()
            .map(|u| self.normalize(u))
            .collect::<Vec<_>>()
            .join("\n");
        let page = async {
            let res = ctx
                .client
                .post(format!("{}/", self.web))
                .form(&[
                    ("op", "checkfiles"),
                    ("process", "Check URLs"),
                    ("list", &list),
                ])
                .send()
                .await?;
            Ok::<_, HostError>(res.text().await?)
        }
        .await;
        urls.iter()
            .map(|u| {
                let page = page.as_ref().map_err(Clone::clone)?;
                let id = Self::file_id(u).unwrap_or_default();
                // Each link gets a table row: <tr><td>link</td><td ...>Found|Not found</td><td>size</td></tr>
                let row = page
                    .split("<tr")
                    .find(|r| r.to_ascii_lowercase().contains(&id))
                    .unwrap_or("");
                let lower = row.to_ascii_lowercase();
                let online = if lower.contains("not found") {
                    Some(false)
                } else if lower.contains("found") {
                    Some(true)
                } else {
                    None
                };
                let size = SIZE_CELL
                    .captures(row)
                    .and_then(|c| html::parse_size(&c[1]));
                Ok(FileInfo {
                    online,
                    size,
                    name: None,
                    md5: None,
                })
            })
            .collect()
    }

    async fn account_info(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<AccountInfo> {
        let cookie = self.login(ctx, creds).await?;
        let page = ctx
            .client
            .get(format!("{}/?op=my_account", self.web))
            .header("Cookie", &cookie)
            .send()
            .await?
            .text()
            .await?;
        let expires_at = EXPIRES
            .captures(&page)
            .and_then(|c| parse_day_month_year(&c[1]));
        Ok(AccountInfo {
            premium: expires_at.is_some_and(|e| e > super::now()),
            expires_at,
            traffic_left: None,
        })
    }

    async fn resolve(
        &self,
        ctx: &Ctx,
        url: &str,
        creds: Option<&Credentials>,
        _password: Option<&str>,
    ) -> HostResult<DirectLink> {
        let Some(creds) = creds else {
            return Err(HostError::CaptchaRequired);
        };
        let id = Self::file_id(url).ok_or(HostError::Offline)?;
        let cookie = self.session(ctx, creds).await?;
        if let Some(link) = self.try_resolve(ctx, &id, &cookie).await? {
            return Ok(link);
        }
        // Session expired: log in again once.
        let cookie = self.login(ctx, creds).await?;
        self.try_resolve(ctx, &id, &cookie)
            .await?
            .ok_or_else(|| HostError::AuthFailed("session rejected after login".into()))
    }
}

/// "12 March 2027" -> unix seconds.
fn parse_day_month_year(s: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let mut p = s.split_whitespace();
    let day: u32 = p.next()?.parse().ok()?;
    let month = p.next()?.to_ascii_lowercase();
    let m = MONTHS.iter().position(|x| month.starts_with(x))? + 1;
    let year: u32 = p.next()?.parse().ok()?;
    super::parse_datetime(&format!("{year:04}-{m:02}-{day:02}"))
}
