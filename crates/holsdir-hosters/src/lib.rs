//! Hoster plugins: turn a share-hoster link into a direct download URL.
//!
//! Three plugin kinds:
//! - [`Hoster`]: one file-hosting site (check links, log in, resolve a direct link)
//! - [`Crawler`]: expands a folder link into file links
//! - [`Debrid`]: a multi-hoster service that resolves links of many hosters
//!
//! Plugins never download bytes themselves; the engine does that with the [`DirectLink`].

use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;

pub mod cnl;
pub mod dlc;
mod html;
pub mod plugins;

pub use plugins::registry;

/// Shared HTTP client for API and page requests (not for the downloads themselves).
#[derive(Clone)]
pub struct Ctx {
    pub client: reqwest::Client,
}

impl Ctx {
    pub fn new() -> Self {
        Self::with_user_agent(
            "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0",
        )
    }

    pub fn with_user_agent(ua: &str) -> Self {
        let client = reqwest::Client::builder()
            .user_agent(ua)
            .timeout(std::time::Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("http client");
        Self { client }
    }
}

impl Default for Ctx {
    fn default() -> Self {
        Self::new()
    }
}

/// What a link check found out.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct FileInfo {
    pub name: Option<String>,
    pub size: Option<u64>,
    pub online: Option<bool>,
    /// Hex MD5, when the hoster publishes one.
    pub md5: Option<String>,
}

/// A link the engine can download right away. Usually valid for minutes only, so it is
/// resolved right before each download attempt and never stored.
#[derive(Debug, Clone, PartialEq)]
pub struct DirectLink {
    pub url: String,
    /// Extra request headers (cookies, referer) the file server expects.
    pub headers: Vec<(String, String)>,
    /// Connections per file the hoster allows for this link; 0 = no plugin limit.
    pub max_conns: u32,
    pub name: Option<String>,
    pub size: Option<u64>,
}

impl DirectLink {
    pub fn new(url: impl Into<String>, max_conns: u32) -> Self {
        Self {
            url: url.into(),
            headers: Vec::new(),
            max_conns,
            name: None,
            size: None,
        }
    }
}

/// Credentials as the user entered them. What `login` and `secret` mean depends on the
/// service (`ServiceInfo` describes the fields).
#[derive(Clone)]
pub struct Credentials {
    /// Stable id, used to cache sessions per account.
    pub account_id: String,
    pub login: String,
    pub secret: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("account_id", &self.account_id)
            .field("login", &self.login)
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AccountInfo {
    pub premium: bool,
    /// Unix seconds.
    pub expires_at: Option<i64>,
    /// Bytes; `None` = unlimited or not reported.
    pub traffic_left: Option<i64>,
}

/// Errors are classified so the engine can react without knowing the hoster.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum HostError {
    #[error("file offline")]
    Offline,
    /// Retry soon (5xx, unexpected responses).
    #[error("{0}")]
    Temporary(String),
    /// The request never got an answer (no connection, timeout). Retried until the network is
    /// back.
    #[error("network: {0}")]
    Network(String),
    /// The hoster asks us to wait (free-mode timers, "try again in").
    #[error("wait {secs}s: {reason}")]
    Wait { secs: u64, reason: String },
    /// This IP hit a limit; another route (account, proxy) may still work.
    #[error("IP limit reached, wait {secs}s")]
    IpBlocked { secs: u64 },
    /// The hoster as a whole is unavailable (maintenance, overload).
    #[error("hoster unavailable: {reason}")]
    HosterDown { secs: u64, reason: String },
    /// The account's traffic or download quota is used up.
    #[error("account quota exceeded")]
    QuotaExceeded,
    /// Credentials are wrong or no longer valid.
    #[error("login failed: {0}")]
    AuthFailed(String),
    /// The account works but can't be used right now (flood lock, too many IPs...).
    #[error("account unavailable: {reason}")]
    AccountUnavailable { secs: u64, reason: String },
    #[error("premium account required")]
    PremiumRequired,
    /// Free mode needs a captcha; holsdir doesn't solve captchas.
    #[error("captcha required (not supported)")]
    CaptchaRequired,
    #[error("file password missing or wrong")]
    PasswordRequired,
    /// The page or API changed in a way the plugin doesn't understand.
    #[error("plugin needs an update: {0}")]
    PluginBroken(String),
}

impl From<reqwest::Error> for HostError {
    fn from(e: reqwest::Error) -> Self {
        if is_network(&e) {
            HostError::Network(e.to_string())
        } else {
            HostError::Temporary(e.to_string())
        }
    }
}

/// Whether the request failed for lack of a working connection rather than a bad answer.
pub fn is_network(e: &reqwest::Error) -> bool {
    e.is_connect() || e.is_timeout() || e.is_request() || e.is_body()
}

pub type HostResult<T> = Result<T, HostError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    Hoster,
    Debrid,
}

/// Describes a service for the UI: what the account fields mean, what is supported.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ServiceInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: ServiceKind,
    /// Label for the login field; `None` = not used.
    pub login_label: Option<&'static str>,
    pub secret_label: &'static str,
    /// Where users find the secret (API key pages etc.).
    pub secret_help: Option<&'static str>,
    pub supports_free: bool,
}

/// Download limits a hoster imposes. The default is no plugin limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Limits {
    /// Simultaneous downloads; 0 = no plugin limit.
    pub max_parallel: u32,
    /// Connections per file; 0 = no plugin limit.
    pub max_conns: u32,
}

#[async_trait]
pub trait Hoster: Send + Sync {
    fn info(&self) -> ServiceInfo;

    /// Whether this plugin handles the (file) link.
    fn matches(&self, url: &str) -> bool;

    /// Canonical form of the link, used for de-duplication and API calls.
    fn normalize(&self, url: &str) -> String {
        url.to_string()
    }

    fn limits(&self, premium: bool) -> Limits;

    /// How many links one `check` call takes; the engine checks bigger lists in parallel calls.
    fn check_batch(&self) -> usize {
        1
    }

    /// Checks links (batched where the hoster allows). Results are in input order.
    async fn check(&self, ctx: &Ctx, urls: &[String]) -> Vec<HostResult<FileInfo>>;

    /// Logs in and reports the account state.
    async fn account_info(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<AccountInfo>;

    /// What the plugin wants kept for the account across restarts (e.g. an API token).
    /// The engine stores it encrypted and drops it when the credentials change.
    fn state(&self, _account_id: &str) -> Option<String> {
        None
    }

    /// Called before each account check with the stored [`Hoster::state`] (`None` if there
    /// is none), which replaces whatever the plugin holds in memory for the account.
    fn restore_state(&self, _account_id: &str, _state: Option<&str>) {}

    /// Resolves a direct link, with an account or (if `creds` is `None`) in free mode.
    async fn resolve(
        &self,
        ctx: &Ctx,
        url: &str,
        creds: Option<&Credentials>,
        password: Option<&str>,
    ) -> HostResult<DirectLink>;
}

/// A link a crawler found in a folder.
#[derive(Debug, Clone, PartialEq)]
pub struct CrawledFile {
    pub url: String,
    pub name: Option<String>,
    pub size: Option<u64>,
}

#[async_trait]
pub trait Crawler: Send + Sync {
    fn matches(&self, url: &str) -> bool;
    async fn crawl(
        &self,
        ctx: &Ctx,
        url: &str,
        password: Option<&str>,
    ) -> HostResult<Vec<CrawledFile>>;
}

#[async_trait]
pub trait Debrid: Send + Sync {
    fn info(&self) -> ServiceInfo;
    /// Domains this service can resolve right now (e.g. "rapidgator.net").
    async fn supported_domains(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<Vec<String>>;
    async fn account_info(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<AccountInfo>;
    async fn resolve(
        &self,
        ctx: &Ctx,
        url: &str,
        creds: &Credentials,
        password: Option<&str>,
    ) -> HostResult<DirectLink>;
}

/// All available plugins.
#[derive(Clone)]
pub struct Registry {
    pub hosters: Vec<Arc<dyn Hoster>>,
    pub crawlers: Vec<Arc<dyn Crawler>>,
    pub debrids: Vec<Arc<dyn Debrid>>,
}

impl Registry {
    pub fn hoster_for(&self, url: &str) -> Option<Arc<dyn Hoster>> {
        self.hosters.iter().find(|h| h.matches(url)).cloned()
    }

    pub fn hoster(&self, id: &str) -> Option<Arc<dyn Hoster>> {
        self.hosters.iter().find(|h| h.info().id == id).cloned()
    }

    pub fn crawler_for(&self, url: &str) -> Option<Arc<dyn Crawler>> {
        self.crawlers.iter().find(|c| c.matches(url)).cloned()
    }

    pub fn debrid(&self, id: &str) -> Option<Arc<dyn Debrid>> {
        self.debrids.iter().find(|d| d.info().id == id).cloned()
    }

    pub fn services(&self) -> Vec<ServiceInfo> {
        self.hosters
            .iter()
            .map(|h| h.info())
            .chain(self.debrids.iter().map(|d| d.info()))
            .collect()
    }
}

/// Host part of a URL without `www.`, lowercased.
pub fn domain_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    Some(
        u.host_str()?
            .trim_start_matches("www.")
            .to_ascii_lowercase(),
    )
}
