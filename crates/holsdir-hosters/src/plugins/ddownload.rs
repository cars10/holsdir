//! DDownload (XFileSharing site): premium via website login cookies. Free mode needs a
//! captcha (unsupported). One connection per file, per the site's limits.
//!
//! The site treats download managers differently by User-Agent: with JDownloader's, the
//! login form has no Turnstile captcha (JDownloader's plugin sets it "re by admin"). So
//! every request here goes out with that User-Agent instead of the shared browser one.
//!
//! Account info (expiry, traffic) comes from the JSON API the official app uses. That API
//! needs no API key (which accounts only have as affiliates): a password login returns a
//! device token. Since late 2026 it refuses new logins without app attestation
//! (`attest_required`); then the account page is read instead: its traffic ring keeps the
//! remaining MB in `data-traffic` (the site notes JDownloader reads it there).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use async_trait::async_trait;
use regex::Regex;

use super::{cookies, location};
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
static NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)class="dk-dl-name"[^>]*>\s*([^<]+?)\s*<"#).unwrap());
static TRAFFIC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"data-traffic="(\d+)""#).unwrap());
static EXPIRES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?is)(?:Premium(?:\s+account)?\s+expire|Active\s+until|Ultimate\s+until).*?(\d{1,2}\s+[A-Za-z]+\s+\d{4})",
    )
    .unwrap()
});
static SIZE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)class="dk-dl-size"[^>]*>\s*([\d.,]+\s*[KMGT]?B)\s*<"#).unwrap()
});

/// Requests spent looking for the backend that holds a session before calling it expired.
const BACKEND_ATTEMPTS: usize = 12;
const USER_AGENT: &str = "JDownloader2";

pub struct Ddownload {
    web: String,
    /// Base URL of the app API.
    api: String,
    /// App API device token per account id. Persisted through [`Hoster::state`]: each API
    /// login adds an entry to the account's "Apps and TVs" list on the site.
    tokens: Mutex<HashMap<String, String>>,
    /// Own client: like the shared one, but with [`USER_AGENT`].
    ctx: Ctx,
    /// Login cookies per account id.
    sessions: Mutex<HashMap<String, String>>,
    /// Backend affinity cookie (`srv=...`) per account. DDownload spreads requests over
    /// several backends and only the one holding the session accepts it; browsers keep
    /// this cookie, so we do too.
    backends: Mutex<HashMap<String, String>>,
}

impl Default for Ddownload {
    fn default() -> Self {
        Self {
            api: "https://api-v2.ddownload.com/api".into(),
            ..Self::with_base("https://ddownload.com")
        }
    }
}

impl Ddownload {
    /// For tests: website at `web`, app API at `web/api`.
    pub fn with_base(web: &str) -> Self {
        let web = web.trim_end_matches('/');
        Self {
            web: web.into(),
            api: format!("{web}/api"),
            tokens: Mutex::default(),
            ctx: Ctx::with_user_agent(USER_AGENT),
            sessions: Mutex::default(),
            backends: Mutex::default(),
        }
    }

    fn file_id(url: &str) -> Option<String> {
        LINK.captures(url).map(|c| c[1].to_ascii_lowercase())
    }

    /// One app API call; returns the whole JSON envelope (`status`, `msg`, `result`).
    async fn api_call(&self, req: reqwest::RequestBuilder) -> HostResult<serde_json::Value> {
        let body = req
            .header("Accept", "application/json")
            .send()
            .await?
            .text()
            .await?;
        serde_json::from_str(&body)
            .map_err(|_| HostError::PluginBroken("ddownload: API answer is not JSON".into()))
    }

    /// `None`: the API won't let this client log in at all (attestation), not a credentials problem.
    async fn api_login(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<Option<String>> {
        let form = [
            ("login", creds.login.as_str()),
            ("password", creds.secret.as_str()),
            ("auth_mode", "device"),
        ];
        let res = self
            .api_call(
                ctx.client
                    .post(format!("{}/auth/login", self.api))
                    .form(&form),
            )
            .await?;
        let msg = res["msg"].as_str().unwrap_or("no message");
        match (
            res["status"].as_i64(),
            res["result"]["device_token"].as_str(),
        ) {
            (Some(200), Some(token)) if !token.is_empty() => {
                self.tokens
                    .lock()
                    .unwrap()
                    .insert(creds.account_id.clone(), token.into());
                Ok(Some(token.into()))
            }
            _ if res["code"] == "attest_required" => Ok(None),
            // Other 403s (app outdated, blocked, ...) aren't proof the password is wrong.
            (Some(403), _) if msg.to_ascii_lowercase().contains("password") => {
                Err(HostError::AuthFailed("wrong username or password".into()))
            }
            _ => Err(HostError::Temporary(format!(
                "ddownload: API login failed ({msg})"
            ))),
        }
    }

    /// `None` when the API refuses this client; see [`Self::api_login`].
    async fn api_account_info(
        &self,
        ctx: &Ctx,
        creds: &Credentials,
    ) -> HostResult<Option<AccountInfo>> {
        let cached = self.tokens.lock().unwrap().get(&creds.account_id).cloned();
        let mut fresh = cached.is_none();
        let mut token = match cached {
            Some(t) => t,
            None => match self.api_login(ctx, creds).await? {
                Some(t) => t,
                None => return Ok(None),
            },
        };
        let res = loop {
            let url = format!("{}/account/info", self.api);
            let res = self
                .api_call(ctx.client.get(url).query(&[("dtoken", &token)]))
                .await?;
            match res["status"].as_i64() {
                Some(200) => break res,
                // Token revoked ("Sign out everywhere"): log in again once.
                Some(403) if !fresh => {
                    fresh = true;
                    self.tokens.lock().unwrap().remove(&creds.account_id);
                    match self.api_login(ctx, creds).await? {
                        Some(t) => token = t,
                        None => return Ok(None),
                    }
                }
                _ => {
                    let msg = res["msg"].as_str().unwrap_or("no message");
                    return Err(HostError::Temporary(format!(
                        "ddownload: account info failed ({msg})"
                    )));
                }
            }
        };
        let info = &res["result"];
        // Server local time read as UTC: an hour or two off, irrelevant for an expiry date.
        let expires_at = info["premium_expire"]
            .as_str()
            .and_then(super::parse_datetime);
        // Daily Ultimate traffic plus bought extra traffic, both in MB.
        let mb = |key: &str| match &info[key] {
            serde_json::Value::String(s) => s.parse::<i64>().ok(),
            v => v.as_i64(),
        };
        let traffic_left =
            mb("traffic_left").map(|t| mb_to_bytes(t + mb("premium_traffic_left").unwrap_or(0)));
        Ok(Some(AccountInfo {
            premium: expires_at.is_some_and(|e| e > super::now()),
            expires_at,
            traffic_left,
        }))
    }

    /// Account info from the website: a login proves the credentials; the account page shows
    /// the expiry date and the traffic left (daily Ultimate traffic plus bought extra, in MB).
    async fn web_account_info(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<AccountInfo> {
        let cookie = self.login(ctx, creds).await?;
        let Some(page) = self.account_page(ctx, creds, &cookie).await? else {
            return Err(HostError::AuthFailed("session rejected after login".into()));
        };
        let expires_at = EXPIRES.captures(&page).and_then(|c| parse_dmy(&c[1]));
        Ok(AccountInfo {
            // shortcut: without a readable expiry a logged-in account counts as premium; a free
            // account then fails per file with "premium required". Parse the page's plan if that bites.
            premium: expires_at.is_none_or(|e| e > super::now()),
            expires_at,
            traffic_left: TRAFFIC
                .captures(&page)
                .and_then(|c| c[1].parse().ok())
                .map(mb_to_bytes),
        })
    }

    /// Submits the site's login form (with its hidden `token`/`rand` fields), like a browser.
    async fn login(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<String> {
        let page_res = ctx.client.get(format!("{}/login", self.web)).send().await?;
        let mut jar = cookies(&page_res);
        let page = page_res.text().await?;
        let form = html::forms(&page)
            .into_iter()
            .find(|f| f.inputs.get("op").is_some_and(|op| op == "login"));
        let (action, mut inputs) = match form {
            Some(f) => (f.action, f.inputs),
            None => (
                String::new(),
                [("op".to_string(), "login".to_string())].into(),
            ),
        };
        inputs.insert("login".into(), creds.login.clone());
        inputs.insert("password".into(), creds.secret.clone());
        let action = if action.starts_with("http") {
            action
        } else {
            format!("{}/", self.web)
        };
        let res = ctx
            .client
            .post(action)
            .header("Cookie", jar.join("; "))
            .form(&inputs)
            .send()
            .await?;
        jar.extend(cookies(&res));
        if !jar.iter().any(|c| c.starts_with("xfss=") && c.len() > 5) {
            let body = res.text().await.unwrap_or_default();
            // The site may demand a Cloudflare Turnstile check; we don't solve captchas.
            if body.contains("cf-turnstile") && !body.to_lowercase().contains("incorrect") {
                return Err(HostError::AccountUnavailable {
                    secs: 3600,
                    reason: "DDownload asked for a captcha at login".into(),
                });
            }
            return Err(HostError::AuthFailed("wrong username or password".into()));
        }
        // The login page assigned a backend (`srv`) and the session exists only there: pin it,
        // or later requests land on backends that don't know the session.
        if let Some(srv) = jar.iter().find(|c| c.starts_with("srv=")) {
            self.backends
                .lock()
                .unwrap()
                .insert(creds.account_id.clone(), srv.clone());
        }
        let cookie = jar
            .into_iter()
            .filter(|c| c.starts_with("xfss=") || c.starts_with("login="))
            .collect::<Vec<_>>()
            .join("; ");
        self.sessions
            .lock()
            .unwrap()
            .insert(creds.account_id.clone(), cookie.clone());
        Ok(cookie)
    }

    fn with_backend(&self, creds: &Credentials, cookie: &str) -> String {
        match self.backends.lock().unwrap().get(&creds.account_id) {
            Some(srv) => format!("{cookie}; {srv}"),
            None => cookie.to_string(),
        }
    }

    /// Finds and pins the backend that knows the session, by asking for the account page,
    /// and returns that page. `None` means no backend accepted the session: it really expired.
    async fn account_page(
        &self,
        ctx: &Ctx,
        creds: &Credentials,
        cookie: &str,
    ) -> HostResult<Option<String>> {
        for attempt in 0..BACKEND_ATTEMPTS {
            let res = ctx
                .client
                .get(format!("{}/?op=my_account", self.web))
                .header("Cookie", self.with_backend(creds, cookie))
                .send()
                .await?;
            let srv = cookies(&res).into_iter().find(|c| c.starts_with("srv="));
            let page = if res.status().is_redirection() {
                String::new()
            } else {
                res.text().await?
            };
            if logged_in(&page) {
                if let Some(srv) = srv {
                    self.backends
                        .lock()
                        .unwrap()
                        .insert(creds.account_id.clone(), srv);
                }
                return Ok(Some(page));
            }
            // Wrong backend (or expired): forget the pin and let the next try land elsewhere.
            self.backends.lock().unwrap().remove(&creds.account_id);
            tracing::debug!(attempt, "ddownload: session not accepted by this backend");
        }
        Ok(None)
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
            return self.follow(ctx, loc, cookie).await.map(Some);
        }
        let page = res.text().await?;
        page_errors(&page)?;
        // The file page looks the same with and without a session; only the answer to the
        // download form tells them apart (premium: redirect to the file server).
        let form = html::forms(&page)
            .into_iter()
            .find(|f| f.inputs.get("op").is_some_and(|op| op == "download2"))
            .ok_or_else(|| HostError::PluginBroken("ddownload: download form not found".into()))?;
        let res = ctx
            .client
            .post(&page_url)
            .header("Cookie", cookie)
            .form(&form.inputs)
            .send()
            .await?;
        if let Some(loc) = location(&res) {
            return self.follow(ctx, loc, cookie).await.map(Some);
        }
        let body = res.text().await?;
        if let Some(c) = DIRECT.captures(&body) {
            return Ok(Some(direct(html::decode_entities(&c[1]), cookie)));
        }
        // The free-download page (countdown/captcha): the session is gone or not premium.
        if body.contains("Countdown") || body.contains("cf-turnstile") || body.contains("h-captcha")
        {
            let account = ctx
                .client
                .get(format!("{}/?op=my_account", self.web))
                .header("Cookie", cookie)
                .send()
                .await?
                .text()
                .await?;
            if !logged_in(&account) {
                return Ok(None);
            }
            return Err(HostError::PremiumRequired);
        }
        page_errors(&body)?;
        // Seen occasionally right after another link was generated; retrying soon works.
        Err(HostError::Temporary(format!(
            "ddownload: no download link in response ({})",
            title(&body)
        )))
    }

    /// Follows redirects within ddownload.com until a file server URL appears.
    async fn follow(&self, ctx: &Ctx, mut loc: String, cookie: &str) -> HostResult<DirectLink> {
        let own_host = url::Url::parse(&self.web)
            .ok()
            .and_then(|u| u.host_str().map(String::from));
        for _ in 0..4 {
            let abs = url::Url::parse(&self.web)
                .and_then(|base| base.join(&loc))
                .map_err(|_| HostError::PluginBroken(format!("ddownload: bad redirect {loc}")))?;
            if abs.host_str().map(String::from) != own_host || abs.path().contains("/d/") {
                return Ok(direct(abs.to_string(), cookie));
            }
            let res = ctx
                .client
                .get(abs.as_str())
                .header("Cookie", cookie)
                .send()
                .await?;
            match location(&res) {
                Some(next) => loc = next,
                None => {
                    let body = res.text().await?;
                    page_errors(&body)?;
                    return DIRECT
                        .captures(&body)
                        .map(|c| direct(html::decode_entities(&c[1]), cookie))
                        .ok_or_else(|| {
                            HostError::Temporary(format!(
                                "ddownload: no download link after redirect ({})",
                                title(&body)
                            ))
                        });
                }
            }
        }
        Err(HostError::Temporary("ddownload: too many redirects".into()))
    }
}

/// The page title, for error messages.
fn title(html: &str) -> String {
    html.split_once("<title>")
        .and_then(|(_, t)| t.split_once("</title>"))
        .map(|(t, _)| t.trim().chars().take(80).collect())
        .unwrap_or_else(|| "no title".into())
}

impl Ddownload {
    async fn check_page(&self, ctx: &Ctx, url: &str) -> HostResult<FileInfo> {
        let Some(id) = Self::file_id(url) else {
            return Ok(FileInfo {
                online: Some(false),
                ..Default::default()
            });
        };
        let page = ctx
            .client
            .get(format!("{}/{id}", self.web))
            .send()
            .await?
            .text()
            .await?;
        // Deleted files answer 200 with an error page.
        if page.contains("File Not Found") || page.contains("no longer available") {
            return Ok(FileInfo {
                online: Some(false),
                ..Default::default()
            });
        }
        let name = NAME.captures(&page).map(|c| html::decode_entities(&c[1]));
        let size = SIZE.captures(&page).and_then(|c| html::parse_size(&c[1]));
        Ok(FileInfo {
            online: name.as_ref().map(|_| true),
            name,
            size,
            md5: None,
        })
    }
}

fn direct(url: String, cookie: &str) -> DirectLink {
    let mut d = DirectLink::new(url, 1);
    d.headers.push(("Cookie".into(), cookie.into()));
    d.headers.push(("User-Agent".into(), USER_AGENT.into()));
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

    /// DDownload has no public link checker, so each file page is read.
    async fn check(&self, _ctx: &Ctx, urls: &[String]) -> Vec<HostResult<FileInfo>> {
        let ctx = &self.ctx;
        let mut out = Vec::with_capacity(urls.len());
        for url in urls {
            out.push(self.check_page(ctx, url).await);
        }
        out
    }

    async fn account_info(&self, _ctx: &Ctx, creds: &Credentials) -> HostResult<AccountInfo> {
        let ctx = &self.ctx;
        match self.api_account_info(ctx, creds).await? {
            Some(info) => Ok(info),
            None => self.web_account_info(ctx, creds).await,
        }
    }

    fn state(&self, account_id: &str) -> Option<String> {
        self.tokens.lock().unwrap().get(account_id).cloned()
    }

    fn restore_state(&self, account_id: &str, state: Option<&str>) {
        let mut tokens = self.tokens.lock().unwrap();
        match state {
            Some(token) => tokens.insert(account_id.into(), token.into()),
            None => tokens.remove(account_id),
        };
    }

    async fn resolve(
        &self,
        _ctx: &Ctx,
        url: &str,
        creds: Option<&Credentials>,
        _password: Option<&str>,
    ) -> HostResult<DirectLink> {
        let ctx = &self.ctx;
        let Some(creds) = creds else {
            return Err(HostError::CaptchaRequired);
        };
        let id = Self::file_id(url).ok_or(HostError::Offline)?;
        let cookie = self.session(ctx, creds).await?;
        if self.account_page(ctx, creds, &cookie).await?.is_some()
            && let Some(link) = self
                .try_resolve(ctx, &id, &self.with_backend(creds, &cookie))
                .await?
        {
            return Ok(link);
        }
        // Session expired: log in again once.
        let rejected = || HostError::AuthFailed("session rejected after login".into());
        let cookie = self.login(ctx, creds).await?;
        if self.account_page(ctx, creds, &cookie).await?.is_none() {
            return Err(rejected());
        }
        self.try_resolve(ctx, &id, &self.with_backend(creds, &cookie))
            .await?
            .ok_or_else(rejected)
    }
}

/// The site counts traffic in MB and shows MB/1000 as GB; pyLoad converts it the same way.
fn mb_to_bytes(mb: i64) -> i64 {
    mb * (1 << 30) / 1000
}

/// Logged-in pages link to the logout action.
fn logged_in(page: &str) -> bool {
    page.contains("op=logout") || page.contains("/logout")
}

/// "26 April 2099" (as on the account page) to a timestamp.
fn parse_dmy(s: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let mut it = s.split_whitespace();
    let day: u32 = it.next()?.parse().ok()?;
    let month = it.next()?.get(..3)?.to_ascii_lowercase();
    let month = MONTHS.iter().position(|m| *m == month)? + 1;
    let year: u32 = it.next()?.parse().ok()?;
    super::parse_datetime(&format!("{year}-{month:02}-{day:02}"))
}
