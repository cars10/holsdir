//! 1fichier: premium via the v1 API (API key, premium accounts only), free mode via the
//! website without any login (no captcha, wait times between downloads), public batch link
//! check and shared-folder crawling.
//!
//! Free mode follows JDownloader's plugin: keep the site's cookies, submit the page's
//! forms one after the other until a download link shows up. The first form goes out at once;
//! the countdown the page runs (about a minute) is only waited out if the site insists.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Value, json};

use super::{cookies, json_u64, location, parse_datetime};
use crate::{
    AccountInfo, CrawledFile, Crawler, Credentials, Ctx, DirectLink, FileInfo, HostError,
    HostResult, Hoster, Limits, ServiceInfo, USER_AGENT, html,
};

const DOMAINS: &str = r"1fichier\.com|alterupload\.com|cjoint\.net|d(?:es)?fichiers\.com|dl4free\.com|megadl\.fr|mesfichiers\.org|piecejointe\.net|pjointe\.com|tenvoi\.com";

static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?i)^https?://(?:www\.)?(?:([a-z0-9]{{5,}})\.)?(?:{DOMAINS})/?(?:\?([a-z0-9]{{5,}}))?(?:[&#].*)?$")).unwrap()
});
static FOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^https?://(?:www\.)?(?:{DOMAINS})/dir/([a-z0-9]+)"
    ))
    .unwrap()
});
static WAIT_MINUTES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:you must wait (?:at least|up to)?\s*(\d+)\s*minutes|Vous devez attendre encore\s*(\d+)\s*minutes)",
    )
    .unwrap()
});
/// The download link as the result pages show it (same patterns as JDownloader).
static DL_LINKS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
    const HOST: &str = r"https?://[a-z0-9_-]+\.(?:1fichier|desfichiers)\.com/";
    [
        format!(r#"(?i)<a href=["']({HOST}[^"']+)["'][^>]*>\s*(?:Click here to download|Start your download)"#),
        format!(r#"(?i)align:middle">\s+<a href=["']({HOST}[a-z0-9]+[^"']*)["']"#),
        format!(r#"(?i)window\.location\s*=\s*["']({HOST}[a-z0-9]+/[^"']*)["']"#),
    ]
    .map(|p| Regex::new(&p).unwrap())
});
/// Seconds the page counts down before its download button works (`var ct = 60;`).
static COUNTDOWN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"var (?:ct|count) = (\d+);").unwrap());
/// No free slot right now. Anchored to the start of a text like in JDownloader: ordinary pages
/// advertise premium in similar words.
static NO_SLOTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)>\s*(?:Free downloads are limited|Free download is temporarily limited due to high demand|all free (?:guest|download) slots are currently in use)",
    )
    .unwrap()
});
/// Longest countdown waited out while resolving; longer ones are reported as a wait.
const MAX_COUNTDOWN: u64 = 5 * 60;
/// Form submissions before giving up on a free download.
const FREE_STEPS: usize = 4;
/// Longest wait for an answer in free mode. Giving up on a slow one would throw away the link
/// the site just issued, and with it a slot.
const FREE_TIMEOUT: Duration = Duration::from_secs(3 * 60);
/// Characters of an unknown page quoted in the error.
const MAX_NOTICE: usize = 500;

pub struct OneFichier {
    web: String,
    api: String,
    /// Pause before each free-mode form post; the site rejects instant posts.
    form_delay: Duration,
    /// The site turned down a form posted before the countdown ended: wait it out first from
    /// now on (until a restart), instead of being turned down for every file.
    wait_countdown: AtomicBool,
}

impl Default for OneFichier {
    fn default() -> Self {
        Self::with_base(
            "https://1fichier.com",
            "https://api.1fichier.com/v1",
            Duration::from_secs(2),
        )
    }
}

impl OneFichier {
    pub fn with_base(web: &str, api: &str, form_delay: Duration) -> Self {
        Self {
            web: web.trim_end_matches('/').into(),
            api: api.trim_end_matches('/').into(),
            form_delay,
            wait_countdown: AtomicBool::new(false),
        }
    }

    fn file_id(url: &str) -> Option<String> {
        let c = LINK.captures(url)?;
        c.get(1)
            .or(c.get(2))
            .map(|m| m.as_str().to_ascii_lowercase())
    }

    async fn api(
        &self,
        ctx: &Ctx,
        creds: &Credentials,
        path: &str,
        body: Value,
    ) -> HostResult<Value> {
        let res = ctx
            .client
            .post(format!("{}{path}", self.api))
            .bearer_auth(&creds.secret)
            .json(&body)
            .send()
            .await?;
        let status = res.status();
        let v: Value = res.json().await.unwrap_or(Value::Null);
        if v["status"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("KO"))
            || !status.is_success()
        {
            let msg = v["message"].as_str().unwrap_or("unknown error");
            return Err(Self::api_error(msg, status.as_u16()));
        }
        Ok(v)
    }

    fn api_error(msg: &str, status: u16) -> HostError {
        let m = msg.to_ascii_lowercase();
        let reason = msg.to_string();
        if status == 404 || m.contains("resource not found") {
            HostError::Offline
        } else if m.contains("invalid password") || m.contains("password not provided") {
            HostError::PasswordRequired
        } else if m.contains("not authenticated") || m.contains("no such user") {
            HostError::AuthFailed(
                "invalid API key (find it at 1fichier.com/console/params.pl)".into(),
            )
        } else if m.contains("must be a customer") {
            HostError::AuthFailed("API keys only work for premium accounts".into())
        } else if m.contains("flood detected") || m.contains("locations allowed") {
            HostError::AccountUnavailable {
                secs: 5 * 60,
                reason,
            }
        } else if m.contains("ip locked") {
            HostError::AccountUnavailable {
                secs: 60 * 60,
                reason,
            }
        } else if m.contains("owner locked") {
            HostError::AuthFailed(reason)
        } else if m.contains("resource not allowed") {
            HostError::PremiumRequired
        } else {
            HostError::Temporary(format!("1fichier: {msg}"))
        }
    }

    /// Free mode: open the page and submit its forms until the link shows up.
    async fn resolve_free(
        &self,
        ctx: &Ctx,
        id: &str,
        password: Option<&str>,
    ) -> HostResult<DirectLink> {
        // Language is forced twice (cookie and parameter), the error texts are matched in English.
        let page_url = format!("{}/?{id}&lg=en", self.web);
        let mut jar = vec!["LG=en".to_string()];
        let mut res = ctx
            .client
            .get(&page_url)
            .timeout(FREE_TIMEOUT)
            .header("Cookie", jar.join("; "))
            .send()
            .await?;
        let mut password_sent = false;
        let mut skipped: Option<u64> = None;
        let mut status = res.status();
        let mut first_page: Option<Vec<String>> = None;
        let mut notice = String::new();
        for step in 0..=FREE_STEPS {
            status = res.status();
            if status.as_u16() == 404 {
                return Err(HostError::Offline);
            }
            for c in cookies(&res) {
                let name = c.split('=').next().unwrap_or_default().to_string();
                jar.retain(|j| j.split('=').next() != Some(&name));
                jar.push(c);
            }
            // Hotlinks redirect straight to the file.
            if let Some(loc) = location(&res) {
                return Ok(free_link(loc, &jar, &page_url));
            }
            let body = res.text().await?;
            // In JDownloader's order: a page with the link may also carry the "one file at a time"
            // notices. Taken for an error, the issued link would be lost and the slot wasted.
            if NO_SLOTS.is_match(&body) {
                return Err(HostError::HosterDown {
                    secs: 15 * 60,
                    reason: "no free download slots".into(),
                });
            }
            if let Some(c) = DL_LINKS.iter().find_map(|r| r.captures(&body)) {
                return Ok(free_link(html::decode_entities(&c[1]), &jar, &page_url));
            }
            let errors = check_page_errors(&body);
            // Limits have nothing to do with the countdown; anything else may.
            if skipped.is_some()
                && !matches!(
                    errors,
                    Err(HostError::IpBlocked { .. } | HostError::Offline)
                )
            {
                self.wait_countdown.store(true, Ordering::Relaxed);
            }
            errors?;
            // What this page says that the first one didn't, for the error below.
            let texts = html::texts(&body);
            let known = first_page.as_deref().unwrap_or_default();
            let new: Vec<&str> = texts
                .iter()
                .filter(|t| !known.contains(t))
                .map(String::as_str)
                .collect();
            notice = new.join(" ").chars().take(MAX_NOTICE).collect();
            first_page.get_or_insert(texts);
            if !status.is_success() || step == FREE_STEPS {
                break;
            }
            let forms = html::forms(&body);
            let Some(form) = forms
                .iter()
                .find(|f| f.method == "post" && f.action.contains(id))
                .or_else(|| forms.iter().find(|f| f.method == "post"))
            else {
                break;
            };
            let mut inputs = form.inputs.clone();
            inputs.remove("save");
            if inputs.contains_key("pass") {
                // The form coming back after a password was sent: it was wrong.
                if password_sent {
                    return Err(HostError::PasswordRequired);
                }
                let pass = password.ok_or(HostError::PasswordRequired)?;
                inputs.insert("pass".into(), pass.to_string());
                password_sent = true;
            }
            inputs.insert("did".into(), "1".into());
            // JDownloader posts the first form without waiting. Should the site answer with
            // another form instead of the link, its countdown (or the first page's) counts.
            let shown = COUNTDOWN
                .captures(&body)
                .and_then(|c| c[1].parse::<u64>().ok());
            let countdown = if step == 0 && !self.wait_countdown.load(Ordering::Relaxed) {
                skipped = shown;
                0
            } else {
                shown.or(skipped.take()).unwrap_or(0)
            };
            if countdown > MAX_COUNTDOWN {
                return Err(HostError::Wait {
                    secs: countdown,
                    reason: "1fichier free download countdown".into(),
                });
            }
            let wait = self.form_delay + Duration::from_secs(countdown);
            if countdown > 0 {
                let until = super::now() + wait.as_secs() as i64;
                ctx.countdown_until.store(until, Ordering::Relaxed);
            }
            tokio::time::sleep(wait).await;
            let action = if form.action.starts_with("http") {
                form.action.clone()
            } else {
                page_url.clone()
            };
            res = ctx
                .client
                .post(action)
                .timeout(FREE_TIMEOUT)
                .header("Cookie", jar.join("; "))
                .form(&inputs)
                .send()
                .await?;
        }
        let msg = format!("1fichier sent no download link (HTTP {status}): {notice}");
        Err(if status.is_success() {
            HostError::PluginBroken(msg)
        } else {
            HostError::Temporary(msg)
        })
    }
}

/// One connection, with the cookies, browser and referer the link was requested with. Free
/// links answer one request only: a second one gets 410 Gone.
fn free_link(url: impl Into<String>, jar: &[String], page_url: &str) -> DirectLink {
    let mut d = DirectLink::new(url, 1);
    d.single_use = true;
    d.headers.push(("Cookie".into(), jar.join("; ")));
    d.headers.push(("User-Agent".into(), USER_AGENT.into()));
    d.headers.push(("Referer".into(), page_url.into()));
    d
}

/// Free-mode limits and maintenance notices on 1fichier pages.
fn check_page_errors(page: &str) -> HostResult<()> {
    let lower = page.to_ascii_lowercase();
    if lower.contains("file not found")
        || lower.contains("the requested file has been deleted")
        || lower.contains("does not exist")
    {
        return Err(HostError::Offline);
    }
    if let Some(c) = WAIT_MINUTES.captures(page) {
        let mins: u64 = c
            .get(1)
            .or(c.get(2))
            .and_then(|m| m.as_str().parse().ok())
            .unwrap_or(5);
        return Err(HostError::IpBlocked {
            secs: mins.max(1) * 60,
        });
    }
    // Like JDownloader, limits of this IP or of the site hold for every link of the hoster:
    // the engine then leaves the others queued instead of asking for each one.
    if lower.contains("your requests are too fast") {
        return Err(HostError::HosterDown {
            secs: 30,
            reason: "1fichier rate limit".into(),
        });
    }
    if lower.contains("internal error") && lower.contains("please try again later") {
        return Err(HostError::HosterDown {
            secs: 5 * 60,
            reason: "1fichier internal error".into(),
        });
    }
    if lower.contains("access to this file is protected")
        || lower.contains("this file is protected")
    {
        return Err(HostError::PremiumRequired);
    }
    if lower.contains("software error:") || lower.contains("can't connect db") {
        return Err(HostError::Temporary("1fichier: server error".into()));
    }
    if lower.contains("ip locked")
        || lower.contains("will be unlocked within 1h")
        || lower.contains("your account will be unlock")
    {
        return Err(HostError::IpBlocked { secs: 3600 });
    }
    // The daily number of free files is used up: names no time, JDownloader waits an hour.
    if lower.contains("the free offer is intended to")
        && (lower.contains("you already downloaded for free more than")
            || lower.contains("it is not designed for intensive or continuous use")
            || lower.contains("these limitations are necessary to"))
    {
        return Err(HostError::IpBlocked { secs: 60 * 60 });
    }
    if lower.contains("you can only download one file at a time")
        || lower.contains("without premium, you must wait")
        || lower.contains("you already downloading")
        || lower.contains("without premium status, you can download only one file at a time")
        || lower.contains("without premium, you can only download one file at a time")
        || lower.contains("votre adresse ip ouvre trop de connexions")
        || lower.contains("without subscription, you can only download one file at")
        || lower.contains("please wait a few seconds before downloading new ones")
        || lower.contains("you must wait for another download")
    {
        return Err(HostError::IpBlocked { secs: 5 * 60 });
    }
    if lower.contains("our services are in maintenance") {
        return Err(HostError::HosterDown {
            secs: 20 * 60,
            reason: "maintenance".into(),
        });
    }
    if lower.contains("not possible to unregistered users") || lower.contains("need a subscription")
    {
        return Err(HostError::PremiumRequired);
    }
    Ok(())
}

#[async_trait]
impl Hoster for OneFichier {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: "1fichier",
            name: "1fichier",
            site: Some("https://1fichier.com"),
            login_label: None,
            secret_label: "API key",
            secret_help: Some("https://1fichier.com/console/params.pl (premium accounts)"),
            supports_free: true,
        }
    }

    fn matches(&self, url: &str) -> bool {
        Self::file_id(url).is_some() && !FOLDER.is_match(url)
    }

    fn normalize(&self, url: &str) -> String {
        Self::file_id(url)
            .map(|id| format!("https://1fichier.com/?{id}"))
            .unwrap_or_else(|| url.into())
    }

    fn limits(&self, premium: bool) -> Limits {
        // Free: one file at a time, one connection (per the 1fichier admins).
        if premium {
            Limits {
                max_parallel: 10,
                max_conns: 0,
            }
        } else {
            Limits {
                max_parallel: 1,
                max_conns: 1,
            }
        }
    }

    fn check_batch(&self) -> usize {
        50
    }

    async fn check(&self, ctx: &Ctx, urls: &[String]) -> Vec<HostResult<FileInfo>> {
        let mut out = Vec::with_capacity(urls.len());
        for batch in urls.chunks(50) {
            let body: String = batch
                .iter()
                .map(|u| {
                    format!(
                        "links[]={}",
                        percent_encoding::utf8_percent_encode(
                            &self.normalize(u),
                            percent_encoding::NON_ALPHANUMERIC
                        )
                    )
                })
                .collect::<Vec<_>>()
                .join("&");
            let res = ctx
                .client
                .post(format!("{}/check_links.pl", self.web))
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(body)
                .send()
                .await;
            let text = match res {
                Ok(r) => r.text().await.map_err(HostError::from),
                Err(e) => Err(e.into()),
            };
            // Lines: "url;name;size", "url;;;NOT FOUND", "url;;;PRIVATE".
            for url in batch {
                out.push(text.clone().map(|t| {
                    let id = Self::file_id(url).unwrap_or_default();
                    let line = t.lines().find(|l| l.to_ascii_lowercase().contains(&id));
                    match line.map(|l| l.splitn(3, ';').collect::<Vec<_>>()) {
                        Some(p)
                            if p.len() == 3
                                && (p[2].contains("NOT FOUND") || p[2].contains("BAD LINK")) =>
                        {
                            FileInfo {
                                online: Some(false),
                                ..Default::default()
                            }
                        }
                        Some(p) if p.len() == 3 && p[2].contains("PRIVATE") => FileInfo {
                            online: Some(true),
                            ..Default::default()
                        },
                        Some(p) if p.len() == 3 => FileInfo {
                            online: Some(true),
                            name: Some(html::decode_entities(p[1])).filter(|n| !n.is_empty()),
                            size: p[2].trim().parse().ok(),
                            md5: None,
                        },
                        _ => FileInfo::default(),
                    }
                }));
            }
        }
        out
    }

    async fn account_info(&self, ctx: &Ctx, creds: &Credentials) -> HostResult<AccountInfo> {
        let v = self.api(ctx, creds, "/user/info.cgi", json!({})).await?;
        let expires_at = v["subscription_end"].as_str().and_then(parse_datetime);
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
        password: Option<&str>,
    ) -> HostResult<DirectLink> {
        let id = Self::file_id(url).ok_or(HostError::Offline)?;
        let Some(creds) = creds else {
            return self.resolve_free(ctx, &id, password).await;
        };
        let canonical = format!("https://1fichier.com/?{id}");
        let mut body = json!({ "url": canonical, "single": 1 });
        if let Some(p) = password {
            body["pass"] = json!(p);
        }
        let v = self
            .api(ctx, creds, "/download/get_token.cgi", body)
            .await?;
        let link = v["url"]
            .as_str()
            .ok_or_else(|| HostError::PluginBroken("1fichier: get_token without url".into()))?;
        Ok(DirectLink::new(link, 0))
    }
}

#[async_trait]
impl Crawler for OneFichier {
    fn matches(&self, url: &str) -> bool {
        FOLDER.is_match(url)
    }

    async fn crawl(
        &self,
        ctx: &Ctx,
        url: &str,
        password: Option<&str>,
    ) -> HostResult<Vec<CrawledFile>> {
        let id = FOLDER
            .captures(url)
            .map(|c| c[1].to_string())
            .ok_or(HostError::Offline)?;
        let target = format!("{}/dir/{id}", self.web);
        let req = match password {
            Some(p) => ctx.client.post(&target).form(&[("json", "1"), ("pass", p)]),
            None => ctx.client.get(&target).query(&[("json", "1")]),
        };
        let res = req.send().await?;
        if res.status().as_u16() == 404 {
            return Err(HostError::Offline);
        }
        let v: Value = res.json().await.map_err(|_| HostError::PasswordRequired)?;
        let files = v
            .as_array()
            .ok_or_else(|| HostError::PluginBroken("1fichier: unexpected folder listing".into()))?;
        Ok(files
            .iter()
            .filter_map(|f| {
                Some(CrawledFile {
                    url: f["link"].as_str()?.to_string(),
                    name: f["filename"].as_str().map(String::from),
                    size: json_u64(&f["size"]),
                })
            })
            .collect())
    }
}
