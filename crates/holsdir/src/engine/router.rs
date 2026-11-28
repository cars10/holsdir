//! Picks how a file gets downloaded: premium account, then debrid, then free mode, and
//! updates account state from what the hoster says.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::db::accounts::{self as acc, Account};
use crate::db::packages as db;
use crate::model::FileView;
use holsdir_hosters::{Credentials, DirectLink, HostError, Limits};

use crate::engine::Inner;
use crate::engine::error::DlError;

/// Debrid host lists are refreshed this often.
const DOMAINS_TTL: i64 = 6 * 3600;
/// Wait used when every account route failed for account reasons.
const NO_ACCOUNT_WAIT: u64 = 15 * 60;

/// (fetched at, supported domains)
type CachedDomains = (i64, Arc<Vec<String>>);

#[derive(Default)]
pub(crate) struct RouterState {
    /// Debrid service id -> (fetched at, supported domains).
    domains: Mutex<HashMap<String, CachedDomains>>,
    /// (debrid account id, hoster id) -> until: that debrid can't serve that hoster right now.
    debrid_cooldown: Mutex<HashMap<(String, String), i64>>,
    /// Hoster id -> until: free mode is IP-blocked.
    free_blocked: Mutex<HashMap<String, i64>>,
}

pub(crate) struct Resolved {
    pub link: DirectLink,
    /// "free", or the account's service id.
    pub route: String,
    pub limits: Limits,
}

enum Route {
    Account(Account),
    Free,
}

fn now() -> i64 {
    crate::db::now()
}

/// Whether some account (premium or debrid) could serve this hoster, for parallel limits.
pub(crate) fn has_account_route(e: &Inner, accounts: &[Account], hoster: &str) -> bool {
    accounts
        .iter()
        .filter(|a| a.usable())
        .any(|a| a.service == hoster || e.registry.debrid(&a.service).is_some())
}

/// The hoster's limits for the route the scheduler will most likely take.
pub(crate) fn hoster_limits(e: &Inner, accounts: &[Account], hoster: &str) -> Limits {
    match e.registry.hoster(hoster) {
        Some(h) => h.limits(has_account_route(e, accounts, hoster)),
        None => Limits {
            max_parallel: 0,
            max_conns: 0,
        },
    }
}

async fn credentials(e: &Inner, a: &Account) -> Option<Credentials> {
    let enc = acc::secret(&e.db, &a.id).await.ok()??;
    match e.vault.decrypt(&enc) {
        Ok(secret) => Some(Credentials {
            account_id: a.id.clone(),
            login: a.login.clone(),
            secret,
        }),
        Err(err) => {
            let _ = acc::set_invalid(&e.db, &a.id, &err.to_string()).await;
            None
        }
    }
}

async fn debrid_supports(e: &Inner, a: &Account, creds: &Credentials, domain: &str) -> bool {
    let Some(debrid) = e.registry.debrid(&a.service) else {
        return false;
    };
    let cached = e.router.domains.lock().unwrap().get(&a.service).cloned();
    let domains = match cached {
        Some((at, d)) if now() - at < DOMAINS_TTL => d,
        _ => match debrid.supported_domains(&e.ctx, creds).await {
            Ok(d) => {
                let d = Arc::new(d);
                e.router
                    .domains
                    .lock()
                    .unwrap()
                    .insert(a.service.clone(), (now(), d.clone()));
                d
            }
            Err(err) => {
                tracing::warn!(service = %a.service, "fetching supported hosts: {err}");
                return false;
            }
        },
    };
    domains.iter().any(|d| d == domain)
}

/// Resolves a direct link for the file, trying routes until one works.
pub(crate) async fn resolve(e: &Inner, file: &FileView) -> Result<Resolved, DlError> {
    let hoster = e
        .registry
        .hoster(&file.hoster)
        .or_else(|| e.registry.hoster_for(&file.url))
        .ok_or_else(|| DlError::Fatal("no plugin for this host".into()))?;
    let hoster_id = hoster.info().id.to_string();
    let domain = holsdir_hosters::domain_of(&file.url).unwrap_or_default();
    let password = db::package_password(&e.db, &file.package_id).await?;
    let remaining = file.size.map(|s| s - file.bytes_done);

    let accounts: Vec<Account> = acc::list(&e.db)
        .await?
        .into_iter()
        .filter(|a| a.usable())
        .collect();
    let mut routes: Vec<Route> = Vec::new();
    for a in accounts.iter().filter(|a| a.service == hoster_id) {
        // Skip accounts that would run out of traffic halfway.
        if a.traffic_left
            .zip(remaining)
            .is_none_or(|(left, need)| left >= need)
        {
            routes.push(Route::Account(a.clone()));
        }
    }
    for a in accounts
        .iter()
        .filter(|a| e.registry.debrid(&a.service).is_some())
    {
        let cooling = e
            .router
            .debrid_cooldown
            .lock()
            .unwrap()
            .get(&(a.id.clone(), hoster_id.clone()))
            .is_some_and(|&t| t > now());
        if !cooling {
            routes.push(Route::Account(a.clone()));
        }
    }
    let free_block = e
        .router
        .free_blocked
        .lock()
        .unwrap()
        .get(&hoster_id)
        .copied()
        .filter(|&t| t > now());
    if hoster.info().supports_free && free_block.is_none() {
        routes.push(Route::Free);
    }

    let mut last_err: Option<HostError> = None;
    let mut account_trouble = false;
    for route in routes {
        let (account, result) = match &route {
            Route::Free => (
                None,
                hoster
                    .resolve(&e.ctx, &file.url, None, password.as_deref())
                    .await,
            ),
            Route::Account(a) => {
                let Some(creds) = credentials(e, a).await else {
                    continue;
                };
                if let Some(debrid) = e.registry.debrid(&a.service) {
                    if !debrid_supports(e, a, &creds, &domain).await {
                        continue;
                    }
                    (
                        Some(a),
                        debrid
                            .resolve(&e.ctx, &file.url, &creds, password.as_deref())
                            .await,
                    )
                } else {
                    (
                        Some(a),
                        hoster
                            .resolve(&e.ctx, &file.url, Some(&creds), password.as_deref())
                            .await,
                    )
                }
            }
        };
        let label = account
            .map(|a| a.service.clone())
            .unwrap_or_else(|| "free".into());
        let err = match result {
            Ok(link) => {
                let limits = hoster.limits(account.is_some());
                return Ok(Resolved {
                    link,
                    route: label,
                    limits,
                });
            }
            Err(err) => err,
        };
        tracing::info!(file = file.id, route = %label, "route failed: {err}");
        let is_debrid = account.is_some_and(|a| e.registry.debrid(&a.service).is_some());
        match (&err, account) {
            (HostError::AuthFailed(msg), Some(a)) => {
                acc::set_invalid(&e.db, &a.id, msg).await?;
                account_trouble = true;
            }
            (HostError::QuotaExceeded, Some(a)) => {
                acc::set_unavailable(
                    &e.db,
                    &a.id,
                    now() + 3 * 3600,
                    "traffic or download quota used up",
                )
                .await?;
                account_trouble = true;
            }
            (HostError::AccountUnavailable { secs, reason }, Some(a)) => {
                acc::set_unavailable(&e.db, &a.id, now() + *secs as i64, reason).await?;
                account_trouble = true;
            }
            (HostError::PremiumRequired, Some(_)) => account_trouble = true,
            (HostError::HosterDown { secs, .. }, Some(a)) if is_debrid => {
                e.router
                    .debrid_cooldown
                    .lock()
                    .unwrap()
                    .insert((a.id.clone(), hoster_id.clone()), now() + *secs as i64);
            }
            // A debrid that can't handle this particular file shouldn't stop other routes.
            (HostError::Temporary(_) | HostError::PluginBroken(_), Some(_)) if is_debrid => {}
            (HostError::IpBlocked { secs }, None) => {
                e.router
                    .free_blocked
                    .lock()
                    .unwrap()
                    .insert(hoster_id.clone(), now() + *secs as i64);
                return Err(map_err(err));
            }
            (HostError::CaptchaRequired, None) => {}
            _ => return Err(map_err(err)),
        }
        last_err = Some(err);
    }

    if account_trouble {
        return Err(DlError::Wait {
            secs: NO_ACCOUNT_WAIT,
            reason: "no usable account right now (check the Accounts page)".into(),
        });
    }
    if let Some(until) = free_block {
        return Err(DlError::Wait {
            secs: (until - now()).max(1) as u64,
            reason: "free-mode limit, waiting".into(),
        });
    }
    Err(match last_err {
        Some(err) => map_err(err),
        None if hoster.info().supports_free => DlError::Fatal("no route available".into()),
        None => DlError::Fatal(format!(
            "{} needs a premium or debrid account (free mode requires a captcha)",
            hoster.info().name
        )),
    })
}

/// Whether a file's error came from a missing or broken account, so a working account may fix
/// it. Matches the messages built below and in [`resolve`]'s fallbacks.
pub(crate) fn account_error(err: &str) -> bool {
    const MARKERS: [&str; 6] = [
        "premium or debrid account",
        "needs a premium account",
        "no usable account",
        "login failed:",
        "account unavailable:",
        "account quota exceeded",
    ];
    MARKERS.iter().any(|m| err.contains(m))
}

fn map_err(err: HostError) -> DlError {
    match err {
        HostError::Offline => DlError::Offline(reqwest::StatusCode::NOT_FOUND),
        HostError::Temporary(m) => DlError::Temporary(m),
        HostError::Wait { secs, reason } => DlError::Wait { secs, reason },
        HostError::IpBlocked { secs } => DlError::Wait {
            secs,
            reason: "IP limit reached".into(),
        },
        HostError::HosterDown { secs, reason } => DlError::Wait {
            secs,
            reason: format!("hoster unavailable: {reason}"),
        },
        HostError::QuotaExceeded
        | HostError::AuthFailed(_)
        | HostError::AccountUnavailable { .. } => DlError::Wait {
            secs: NO_ACCOUNT_WAIT,
            reason: err.to_string(),
        },
        HostError::PremiumRequired => DlError::Fatal("this file needs a premium account".into()),
        HostError::CaptchaRequired => {
            DlError::Fatal("free mode needs a captcha; add a premium or debrid account".into())
        }
        HostError::PasswordRequired => {
            DlError::Fatal("file password missing or wrong (set it on the package)".into())
        }
        HostError::PluginBroken(m) => DlError::Fatal(format!("plugin needs an update: {m}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_errors_are_recognised() {
        let account = [
            HostError::PremiumRequired,
            HostError::CaptchaRequired,
            HostError::QuotaExceeded,
            HostError::AuthFailed("wrong username or password".into()),
            HostError::AccountUnavailable {
                secs: 60,
                reason: "flood lock".into(),
            },
        ];
        for err in account {
            let msg = map_err(err).to_string();
            assert!(account_error(&msg), "{msg}");
        }
        for err in [HostError::Offline, HostError::Temporary("timeout".into())] {
            let msg = map_err(err).to_string();
            assert!(!account_error(&msg), "{msg}");
        }
        assert!(account_error(
            "no usable account right now (check the Accounts page)"
        ));
        assert!(account_error(
            "DDownload needs a premium or debrid account (free mode requires a captcha)"
        ));
    }
}
