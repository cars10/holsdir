//! Picks how a file gets downloaded: premium account, then free mode, and
//! updates account state from what the hoster says.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::db::accounts::{self as acc, Account, AccountStatus};
use crate::db::packages as db;
use crate::model::{FileView, LogLevel};
use holsdir_hosters::{Credentials, Ctx, DirectLink, HostError, Limits};

use crate::engine::Inner;
use crate::engine::error::DlError;

/// Wait used when every account route failed for account reasons.
const NO_ACCOUNT_WAIT: u64 = 15 * 60;

/// Ends the error of a file that failed because its hoster had no usable account at all.
pub(crate) const NO_ACCOUNT: &str = "needs a premium account (free mode requires a captcha)";

#[derive(Default)]
pub(crate) struct RouterState {
    /// Hoster id -> (until, reason): free mode is blocked for every link of the hoster (IP
    /// limit, no free slots, maintenance).
    free_blocked: Mutex<HashMap<String, (i64, String)>>,
}

impl RouterState {
    /// Forgets that this IP hit the hoster's limit.
    pub(crate) fn unblock_free(&self, hoster: &str) {
        self.free_blocked.lock().unwrap().remove(hoster);
    }

    /// Until when free mode is blocked for the hoster, and why.
    pub(crate) fn free_block(&self, hoster: &str) -> Option<(i64, String)> {
        let blocked = self.free_blocked.lock().unwrap();
        blocked.get(hoster).filter(|(t, _)| *t > now()).cloned()
    }

    /// When the next free-mode block ends, for the scheduler to try again.
    pub(crate) fn next_unblock(&self) -> Option<i64> {
        let blocked = self.free_blocked.lock().unwrap();
        blocked
            .values()
            .map(|(t, _)| *t)
            .filter(|&t| t > now())
            .min()
    }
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

/// Whether some premium account could serve this hoster, for parallel limits.
pub(crate) fn has_account_route(accounts: &[Account], hoster: &str) -> bool {
    accounts.iter().any(|a| a.usable() && a.service == hoster)
}

/// The hoster's limits for the route the scheduler will most likely take.
pub(crate) fn hoster_limits(e: &Inner, accounts: &[Account], hoster: &str) -> Limits {
    e.registry
        .hoster(hoster)
        .map(|h| h.limits(has_account_route(accounts, hoster)))
        .unwrap_or_default()
}

async fn credentials(e: &Inner, a: &Account) -> Option<(Credentials, acc::Login)> {
    let used = acc::login(&e.db, &a.id).await.ok()??;
    match e.vault.decrypt(&used.secret_enc) {
        Ok(secret) => {
            let creds = Credentials {
                account_id: a.id.clone(),
                login: used.login.clone(),
                secret,
            };
            Some((creds, used))
        }
        Err(err) => {
            let _ = acc::set_invalid(&e.db, &a.id, &used, &err.to_string()).await;
            e.emit_account(&a.id).await;
            None
        }
    }
}

/// What the hoster says about the file, if anything.
pub(crate) async fn check_one(e: &Inner, file: &FileView) -> Option<holsdir_hosters::FileInfo> {
    let hoster = e.registry.hoster(&file.hoster)?;
    let mut infos = hoster
        .check(&e.ctx, std::slice::from_ref(&file.url))
        .await
        .into_iter();
    infos.next()?.ok()
}

/// Resolves a direct link for the file, trying routes until one works.
pub(crate) async fn resolve(e: &Inner, ctx: &Ctx, file: &FileView) -> Result<Resolved, DlError> {
    let hoster = e
        .registry
        .hoster(&file.hoster)
        .or_else(|| e.registry.hoster_for(&file.url))
        .ok_or_else(|| DlError::Fatal("no plugin for this host".into()))?;
    let hoster_id = hoster.info().id.to_string();
    let password = db::package_password(&e.db, &file.package_id).await?;
    let remaining = file.size.map(|s| s - file.bytes_done);

    let accounts: Vec<Account> = acc::list(&e.db)
        .await?
        .into_iter()
        .filter(|a| a.usable())
        .collect();
    // Accounts that would run out of traffic halfway are skipped; the file then waits for
    // their traffic to come back instead of failing.
    let (premium, short_on_traffic): (Vec<&Account>, Vec<&Account>) = accounts
        .iter()
        .filter(|a| a.service == hoster_id)
        .partition(|a| {
            a.traffic_left
                .zip(remaining)
                .is_none_or(|(left, need)| left >= need)
        });
    let mut routes: Vec<Route> = premium.into_iter().cloned().map(Route::Account).collect();
    let free_block = e.router.free_block(&hoster_id);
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
                    .resolve(ctx, &file.url, None, password.as_deref())
                    .await,
            ),
            Route::Account(a) => {
                let Some((creds, used)) = credentials(e, a).await else {
                    continue;
                };
                (
                    Some((a, used)),
                    hoster
                        .resolve(ctx, &file.url, Some(&creds), password.as_deref())
                        .await,
                )
            }
        };
        let label = account
            .as_ref()
            .map(|(a, _)| a.service.clone())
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
        let via = match &account {
            Some((a, _)) => format!("{} account {}", a.service, a.login),
            None => "free download".into(),
        };
        let msg = format!("{}: {via} failed: {err}", file.name);
        e.log(Some(&file.package_id), LogLevel::Warn, &msg).await;
        match (&err, &account) {
            (HostError::AuthFailed(msg), Some((a, used))) => {
                acc::set_invalid(&e.db, &a.id, used, msg).await?;
                e.emit_account(&a.id).await;
                let note = format!("{via}: login rejected ({msg}); not used until checked again");
                e.log(None, LogLevel::Warn, &note).await;
                account_trouble = true;
            }
            (HostError::QuotaExceeded, Some((a, used))) => {
                acc::set_unavailable(
                    &e.db,
                    &a.id,
                    used,
                    now() + 3 * 3600,
                    "traffic or download quota used up",
                )
                .await?;
                e.emit_account(&a.id).await;
                let note = format!("{via}: quota used up; not used for 3h");
                e.log(None, LogLevel::Warn, &note).await;
                account_trouble = true;
            }
            (HostError::AccountUnavailable { secs, reason }, Some((a, used))) => {
                acc::set_unavailable(&e.db, &a.id, used, now() + *secs as i64, reason).await?;
                e.emit_account(&a.id).await;
                let wait = crate::engine::human::duration(std::time::Duration::from_secs(*secs));
                let note = format!("{via}: unavailable ({reason}); not used for {wait}");
                e.log(None, LogLevel::Warn, &note).await;
                account_trouble = true;
            }
            (HostError::PremiumRequired, Some(_)) => account_trouble = true,
            (HostError::IpBlocked { secs } | HostError::HosterDown { secs, .. }, None) => {
                let err = DlError::from(err.clone());
                if let DlError::Wait { reason, .. } = &err {
                    let until = now() + *secs as i64;
                    let mut blocked = e.router.free_blocked.lock().unwrap();
                    blocked.insert(hoster_id.clone(), (until, reason.clone()));
                }
                return Err(err);
            }
            (HostError::CaptchaRequired, None) => {}
            _ => return Err(err.into()),
        }
        last_err = Some(err);
    }

    // Read again: the loop above, or another file meanwhile, may have paused an account.
    let account_back = acc::list(&e.db)
        .await?
        .into_iter()
        .filter(|a| a.enabled && a.service == hoster_id && a.status == AccountStatus::Unavailable)
        .filter_map(|a| a.unavailable_until)
        .min();
    let no_account = || DlError::Wait {
        secs: account_back.map_or(NO_ACCOUNT_WAIT, |t| {
            (t - now()).clamp(1, NO_ACCOUNT_WAIT as i64) as u64
        }),
        reason: "no usable account right now (check the Accounts page)".into(),
    };
    if account_trouble {
        return Err(no_account());
    }
    if !short_on_traffic.is_empty() {
        return Err(DlError::Wait {
            secs: NO_ACCOUNT_WAIT,
            reason: "waiting for account traffic: not enough left for this file".into(),
        });
    }
    if let Some((until, reason)) = free_block {
        return Err(DlError::Wait {
            secs: (until - now()).max(1) as u64,
            reason,
        });
    }
    // A paused account comes back by itself: wait for it instead of failing the file.
    if account_back.is_some() {
        return Err(no_account());
    }
    Err(match last_err {
        Some(err) => err.into(),
        None if hoster.info().supports_free => DlError::Fatal("no route available".into()),
        None => DlError::NoAccount(format!("{} {NO_ACCOUNT}", hoster.info().name)),
    })
}

/// Whether a file's error came from a missing or broken account, so a working account may fix
/// it. Matches the messages built below and in [`resolve`]'s fallbacks.
pub(crate) fn account_error(err: &str) -> bool {
    const MARKERS: [&str; 7] = [
        "account traffic",
        "add a premium account",
        "needs a premium account",
        "no usable account",
        "login failed:",
        "account unavailable:",
        "account quota exceeded",
    ];
    MARKERS.iter().any(|m| err.contains(m))
}

impl From<HostError> for DlError {
    fn from(err: HostError) -> Self {
        match err {
            HostError::Offline => Self::Offline(reqwest::StatusCode::NOT_FOUND),
            HostError::Temporary(m) => Self::Temporary(m),
            HostError::Network(m) => Self::Network(m),
            HostError::Wait { secs, reason } => Self::Wait { secs, reason },
            HostError::IpBlocked { secs } => Self::Wait {
                secs,
                reason: "free download limit reached".into(),
            },
            HostError::HosterDown { secs, reason } => Self::Wait {
                secs,
                reason: format!("hoster unavailable: {reason}"),
            },
            HostError::QuotaExceeded
            | HostError::AuthFailed(_)
            | HostError::AccountUnavailable { .. } => Self::Wait {
                secs: NO_ACCOUNT_WAIT,
                reason: err.to_string(),
            },
            HostError::PremiumRequired => Self::Fatal("this file needs a premium account".into()),
            HostError::CaptchaRequired => {
                Self::Fatal("free mode needs a captcha; add a premium account".into())
            }
            HostError::PasswordRequired => {
                Self::Fatal("file password missing or wrong (set it on the package)".into())
            }
            HostError::PluginBroken(_) => Self::Temporary(err.to_string()),
        }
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
            let msg = DlError::from(err).to_string();
            assert!(account_error(&msg), "{msg}");
        }
        for err in [HostError::Offline, HostError::Temporary("timeout".into())] {
            let msg = DlError::from(err).to_string();
            assert!(!account_error(&msg), "{msg}");
        }
        assert!(account_error(
            "no usable account right now (check the Accounts page)"
        ));
        assert!(account_error(
            "waiting for account traffic: not enough left for this file"
        ));
        assert!(account_error(
            "DDownload needs a premium account (free mode requires a captcha)"
        ));
    }
}
