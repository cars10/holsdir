//! Rapidgator: API v2 (https://rapidgator.net/article/api/index) for accounts; free mode
//! needs a captcha and is not supported.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use async_trait::async_trait;
use regex::Regex;
use serde_json::Value;

use super::json_u64;
use crate::{
    AccountInfo, Credentials, Ctx, DirectLink, FileInfo, HostError, HostResult, Hoster, Limits,
    ServiceInfo, ServiceKind,
};

static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^https?://(?:www\.)?(?:rapidgator\.(?:net|asia)|rg\.to)/file/([a-z0-9]+)")
        .unwrap()
});
static TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<title>Download file (.+?)</title>").unwrap());
static SIZE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)File size:\s*<strong>([\d.,]+\s*[KMGT]?B)</strong>").unwrap()
});

pub struct Rapidgator {
    web: String,
    api: String,
    /// Access tokens per account id.
    tokens: Mutex<HashMap<String, String>>,
}

impl Default for Rapidgator {
    fn default() -> Self {
        Self::with_base("https://rapidgator.net")
    }
}

impl Rapidgator {
    pub fn with_base(web: &str) -> Self {
        let web = web.trim_end_matches('/').to_string();
        Self {
            api: format!("{web}/api/v2"),
            web,
            tokens: Mutex::default(),
        }
    }

    fn file_id(url: &str) -> Option<String> {
        LINK.captures(url).map(|c| c[1].to_ascii_lowercase())
    }

    async fn login(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<(String, Value)> {
        let res = ctx
            .client
            .get(format!("{}/user/login", self.api))
            .query(&[
                ("login", creds.login.as_str()),
                ("password", creds.secret.as_str()),
            ])
            .send()
            .await?;
        let v: Value = res.json().await?;
        match v["status"].as_i64() {
            Some(200) => {
                let token = v["response"]["token"].as_str().ok_or_else(|| {
                    HostError::PluginBroken("rapidgator: login response without token".into())
                })?;
                self.tokens
                    .lock()
                    .unwrap()
                    .insert(creds.account_id.clone(), token.to_string());
                Ok((token.to_string(), v["response"]["user"].clone()))
            }
            _ => Err(Self::error(&v, false)),
        }
    }

    fn error(v: &Value, file_call: bool) -> HostError {
        let details = v["details"].as_str().unwrap_or("unknown error").to_string();
        match v["status"].as_i64() {
            Some(404) if file_call => HostError::Offline,
            Some(423) => HostError::QuotaExceeded,
            Some(401) => HostError::AuthFailed(details),
            _ if details.contains("Exceeded traffic") => HostError::QuotaExceeded,
            _ if details.contains("Denied by IP") => HostError::AccountUnavailable {
                secs: 2 * 3600,
                reason: details,
            },
            _ => HostError::Temporary(format!("rapidgator: {details}")),
        }
    }

    /// Calls a file endpoint; logs in again once when the token expired.
    async fn file_call(
        &self,
        ctx: &Ctx,
        creds: &Credentials,
        method: &str,
        file_id: &str,
    ) -> HostResult<Value> {
        for attempt in 0..2 {
            let cached = self.tokens.lock().unwrap().get(&creds.account_id).cloned();
            let token = match cached {
                Some(t) if attempt == 0 => t,
                _ => self.login(ctx, creds).await?.0,
            };
            let v: Value = ctx
                .client
                .get(format!("{}/file/{method}", self.api))
                .query(&[("token", token.as_str()), ("file_id", file_id)])
                .send()
                .await?
                .json()
                .await?;
            match v["status"].as_i64() {
                Some(200) => return Ok(v["response"].clone()),
                Some(401) if attempt == 0 => continue,
                _ => return Err(Self::error(&v, true)),
            }
        }
        unreachable!()
    }
}

#[async_trait]
impl Hoster for Rapidgator {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: "rapidgator",
            name: "Rapidgator",
            kind: ServiceKind::Hoster,
            login_label: Some("Email"),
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
            .map(|id| format!("https://rapidgator.net/file/{id}"))
            .unwrap_or_else(|| url.into())
    }

    fn limits(&self, _premium: bool) -> Limits {
        Limits {
            max_parallel: 0,
            max_conns: 5,
        }
    }

    async fn check(&self, ctx: &Ctx, urls: &[String]) -> Vec<HostResult<FileInfo>> {
        let mut out = Vec::with_capacity(urls.len());
        for url in urls {
            out.push(self.check_page(ctx, url).await);
        }
        out
    }

    async fn account_info(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<AccountInfo> {
        let (_, user) = self.login(ctx, creds).await?;
        Ok(AccountInfo {
            premium: user["is_premium"].as_bool().unwrap_or(false),
            expires_at: user["premium_end_time"].as_i64(),
            traffic_left: user["traffic"]["left"].as_i64(),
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
        let info = self.file_call(ctx, creds, "info", &id).await?;
        let dl = self.file_call(ctx, creds, "download", &id).await?;
        let delay = dl["delay"].as_u64().unwrap_or(0);
        if delay > 0 {
            return Err(HostError::Wait {
                secs: delay,
                reason: "rapidgator asked to wait".into(),
            });
        }
        let url = dl["download_url"]
            .as_str()
            .ok_or_else(|| HostError::PluginBroken("rapidgator: no download_url".into()))?;
        let size = json_u64(&info["file"]["size"]);
        // Small files don't benefit from (and sometimes break with) several connections.
        let conns = if size.is_some_and(|s| s <= 2 << 20) {
            1
        } else {
            5
        };
        let mut link = DirectLink::new(url.replace("http://", "https://"), conns);
        link.name = info["file"]["name"].as_str().map(String::from);
        link.size = size;
        Ok(link)
    }
}

impl Rapidgator {
    async fn check_page(&self, ctx: &Ctx, url: &str) -> HostResult<FileInfo> {
        let id = Self::file_id(url).ok_or(HostError::Offline)?;
        let res = ctx
            .client
            .get(format!("{}/file/{id}", self.web))
            .header("Cookie", "lang=en")
            .send()
            .await?;
        if res.status().as_u16() == 404 {
            return Ok(FileInfo {
                online: Some(false),
                ..Default::default()
            });
        }
        let html = res.text().await?;
        if html.contains("404 File not found") || html.contains(">Error 404") {
            return Ok(FileInfo {
                online: Some(false),
                ..Default::default()
            });
        }
        let name = TITLE
            .captures(&html)
            .map(|c| crate::html::decode_entities(c[1].trim()));
        let size = SIZE
            .captures(&html)
            .and_then(|c| crate::html::parse_size(&c[1]));
        Ok(FileInfo {
            online: name.as_ref().map(|_| true),
            name,
            size,
            md5: None,
        })
    }
}
