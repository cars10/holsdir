//! Real-Debrid: https://api.real-debrid.com (private API token from real-debrid.com/apitoken).

use async_trait::async_trait;
use serde_json::Value;

use super::{json_u64, now};
use crate::{
    AccountInfo, Credentials, Ctx, Debrid, DirectLink, HostError, HostResult, ServiceInfo,
    ServiceKind,
};

pub struct RealDebrid {
    api: String,
}

impl Default for RealDebrid {
    fn default() -> Self {
        Self::with_base("https://api.real-debrid.com/rest/1.0")
    }
}

impl RealDebrid {
    pub fn with_base(api: &str) -> Self {
        Self {
            api: api.trim_end_matches('/').into(),
        }
    }

    async fn call(
        &self,
        ctx: &Ctx,
        creds: Option<&Credentials>,
        path: &str,
        form: Option<&[(&str, &str)]>,
    ) -> HostResult<Value> {
        let url = format!("{}{path}", self.api);
        let mut req = match form {
            Some(f) => ctx.client.post(url).form(f),
            None => ctx.client.get(url),
        };
        if let Some(c) = creds {
            req = req.bearer_auth(&c.secret);
        }
        let res = req.send().await?;
        let status = res.status();
        let body: Value = res.json().await.unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(body);
        }
        let msg = body["error"]
            .as_str()
            .unwrap_or("unknown error")
            .to_string();
        Err(match body["error_code"].as_i64() {
            Some(8) => HostError::AuthFailed("invalid or expired API token".into()),
            Some(9 | 20) => HostError::PremiumRequired,
            Some(14 | 15) => HostError::AuthFailed(msg),
            Some(16 | 17 | 18 | 19 | 25) => HostError::HosterDown {
                secs: 15 * 60,
                reason: msg,
            },
            Some(5 | 21 | 34) => HostError::Wait {
                secs: 60,
                reason: msg,
            },
            Some(22) => HostError::AccountUnavailable {
                secs: 60 * 60,
                reason: msg,
            },
            Some(23 | 36) => HostError::QuotaExceeded,
            Some(7 | 24 | 35) => HostError::Offline,
            _ if status.as_u16() == 401 => {
                HostError::AuthFailed("invalid or expired API token".into())
            }
            _ if status.as_u16() == 403 => HostError::PremiumRequired,
            _ => HostError::Temporary(format!("Real-Debrid: {msg} (HTTP {status})")),
        })
    }
}

#[async_trait]
impl Debrid for RealDebrid {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: "realdebrid",
            name: "Real-Debrid",
            kind: ServiceKind::Debrid,
            login_label: None,
            secret_label: "API token",
            secret_help: Some("https://real-debrid.com/apitoken"),
            supports_free: false,
        }
    }

    async fn supported_domains(&self, ctx: &Ctx, _creds: &Credentials) -> HostResult<Vec<String>> {
        let v = self.call(ctx, None, "/hosts/domains", None).await?;
        Ok(v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|d| d.as_str().map(str::to_ascii_lowercase))
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn account_info(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<AccountInfo> {
        let u = self.call(ctx, Some(creds), "/user", None).await?;
        let premium = u["type"].as_str() == Some("premium");
        let secs_left = u["premium"].as_i64().unwrap_or(0);
        Ok(AccountInfo {
            premium,
            expires_at: (premium && secs_left > 0).then(|| now() + secs_left),
            traffic_left: None,
        })
    }

    async fn resolve(
        &self,
        ctx: &Ctx,
        url: &str,
        creds: &Credentials,
        password: Option<&str>,
    ) -> HostResult<DirectLink> {
        let mut form = vec![("link", url)];
        if let Some(p) = password {
            form.push(("password", p));
        }
        let v = self
            .call(ctx, Some(creds), "/unrestrict/link", Some(&form))
            .await?;
        let Some(download) = v["download"].as_str() else {
            return Err(HostError::PluginBroken(
                "Real-Debrid: no download link in response".into(),
            ));
        };
        // `chunks` is the connection limit for this link; <= 0 means unlimited.
        let chunks = v["chunks"].as_i64().unwrap_or(0).max(0) as u32;
        let mut link = DirectLink::new(download, chunks);
        link.name = v["filename"].as_str().map(String::from);
        link.size = json_u64(&v["filesize"]);
        Ok(link)
    }
}
