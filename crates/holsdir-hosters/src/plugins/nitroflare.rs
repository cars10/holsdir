//! NitroFlare: API v2 with user + premium key. Free mode needs a captcha (unsupported).

use std::sync::LazyLock;

use async_trait::async_trait;
use regex::Regex;
use serde_json::Value;

use super::{json_u64, parse_datetime};
use crate::{
    AccountInfo, Credentials, Ctx, DirectLink, FileInfo, HostError, HostResult, Hoster, Limits,
    ServiceInfo, ServiceKind,
};

static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^https?://(?:www\.)?(?:nitroflare\.com|nitro\.download)/view/([a-z0-9]+)")
        .unwrap()
});

pub struct Nitroflare {
    api: String,
}

impl Default for Nitroflare {
    fn default() -> Self {
        Self::with_base("https://nitroflare.com/api/v2")
    }
}

impl Nitroflare {
    pub fn with_base(api: &str) -> Self {
        Self {
            api: api.trim_end_matches('/').into(),
        }
    }

    fn file_id(url: &str) -> Option<String> {
        LINK.captures(url).map(|c| c[1].to_ascii_uppercase())
    }

    async fn call(&self, ctx: &Ctx, method: &str, query: &[(&str, &str)]) -> HostResult<Value> {
        let v: Value = ctx
            .client
            .get(format!("{}/{method}", self.api))
            .query(query)
            .send()
            .await?
            .json()
            .await?;
        if v["type"].as_str() == Some("success") {
            return Ok(v["result"].clone());
        }
        let msg = v["message"].as_str().unwrap_or("unknown error").to_string();
        Err(match v["code"].as_i64() {
            Some(1) => HostError::PremiumRequired,
            Some(4) => HostError::Offline,
            Some(8) => HostError::AuthFailed(msg),
            // The API wants a captcha solved once per IP; that has to happen in a browser.
            Some(12) => HostError::AccountUnavailable {
                secs: 30 * 60,
                reason:
                    "NitroFlare requires a one-time captcha: log in on nitroflare.com from this IP"
                        .into(),
            },
            _ => HostError::Temporary(format!("nitroflare: {msg}")),
        })
    }
}

#[async_trait]
impl Hoster for Nitroflare {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: "nitroflare",
            name: "NitroFlare",
            kind: ServiceKind::Hoster,
            login_label: Some("Email"),
            secret_label: "Premium key",
            secret_help: Some("Shown in your NitroFlare account under premium key"),
            supports_free: false,
        }
    }

    fn matches(&self, url: &str) -> bool {
        LINK.is_match(url)
    }

    fn normalize(&self, url: &str) -> String {
        Self::file_id(url)
            .map(|id| format!("https://nitroflare.com/view/{id}"))
            .unwrap_or_else(|| url.into())
    }

    fn limits(&self, _premium: bool) -> Limits {
        Limits {
            max_parallel: 0,
            max_conns: 0,
        }
    }

    async fn check(&self, ctx: &Ctx, urls: &[String]) -> Vec<HostResult<FileInfo>> {
        let ids: Vec<Option<String>> = urls.iter().map(|u| Self::file_id(u)).collect();
        let joined = ids.iter().flatten().cloned().collect::<Vec<_>>().join(",");
        let result = self.call(ctx, "getFileInfo", &[("files", &joined)]).await;
        ids.iter()
            .map(|id| {
                let Some(id) = id else {
                    return Ok(FileInfo {
                        online: Some(false),
                        ..Default::default()
                    });
                };
                let r = result.as_ref().map_err(Clone::clone)?;
                let f = &r["files"][id];
                Ok(FileInfo {
                    online: f["status"].as_str().map(|s| s == "online"),
                    name: f["name"].as_str().map(String::from),
                    size: json_u64(&f["size"]),
                    md5: None,
                })
            })
            .collect()
    }

    async fn account_info(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<AccountInfo> {
        let r = self
            .call(
                ctx,
                "getKeyInfo",
                &[("user", &creds.login), ("premiumKey", &creds.secret)],
            )
            .await?;
        let premium = r["status"].as_str() == Some("active");
        Ok(AccountInfo {
            premium,
            expires_at: r["expiryDate"].as_str().and_then(parse_datetime),
            traffic_left: json_u64(&r["trafficLeft"]).map(|t| t as i64),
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
        let r = self
            .call(
                ctx,
                "getDownloadLink",
                &[
                    ("file", &id),
                    ("user", &creds.login),
                    ("premiumKey", &creds.secret),
                ],
            )
            .await?;
        let link = r["url"]
            .as_str()
            .ok_or_else(|| HostError::PluginBroken("nitroflare: no url".into()))?;
        let mut d = DirectLink::new(link, 0);
        d.name = r["name"].as_str().map(String::from);
        d.size = json_u64(&r["size"]);
        Ok(d)
    }
}
