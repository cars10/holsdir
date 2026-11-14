//! Plain http(s) links on any server: the catch-all for links no other plugin handles.

use async_trait::async_trait;

use crate::{
    AccountInfo, Credentials, Ctx, DirectLink, FileInfo, HostError, HostResult, Hoster, Limits,
    ServiceInfo, ServiceKind,
};

pub struct Direct;

#[async_trait]
impl Hoster for Direct {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: "direct",
            name: "Direct HTTP",
            kind: ServiceKind::Hoster,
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

    /// The engine's probe request learns name and size; nothing to do up front.
    async fn check(&self, _ctx: &Ctx, urls: &[String]) -> Vec<HostResult<FileInfo>> {
        urls.iter().map(|_| Ok(FileInfo::default())).collect()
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
