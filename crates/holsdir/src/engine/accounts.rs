//! Account management and periodic account checks.

use std::collections::HashSet;
use std::sync::{Arc, Weak};
use std::time::Duration;

use crate::db::accounts::{self as acc, Account, AccountStatus, AccountUpdate, CheckResult};
use crate::events::Event;
use crate::model::LogLevel;
use holsdir_hosters::{AccountInfo, HostError};
use serde::Deserialize;
use utoipa::ToSchema;

use crate::engine::{Engine, EngineError, Inner, router};

/// Accounts are re-checked when their last check is older than this.
const RECHECK_AFTER: i64 = 6 * 3600;
/// ...or than this while the account is unavailable or files wait for an account, so a quota
/// reset or refilled traffic is noticed soon.
const RECHECK_BLOCKED: i64 = 30 * 60;

#[derive(Deserialize, ToSchema)]
pub struct AccountInput {
    /// Service id from `GET /services`, e.g. "1fichier" or "ddownload".
    pub service: String,
    #[serde(default)]
    pub login: String,
    /// Password, API key or token, depending on the service.
    pub secret: String,
    #[serde(default)]
    pub priority: i64,
}

#[derive(Deserialize, ToSchema, Default)]
pub struct AccountPatch {
    pub login: Option<String>,
    pub secret: Option<String>,
    pub enabled: Option<bool>,
    pub priority: Option<i64>,
}

impl Engine {
    pub async fn accounts(&self) -> Result<Vec<Account>, EngineError> {
        Ok(acc::list(&self.inner.db).await?)
    }

    /// Adds an account and checks it right away, so the caller sees whether it works.
    pub async fn add_account(&self, input: AccountInput) -> Result<Account, EngineError> {
        let e = &self.inner;
        let info = e
            .registry
            .services()
            .into_iter()
            .find(|s| s.id == input.service && s.id != "direct")
            .ok_or_else(|| EngineError::Invalid(format!("unknown service: {}", input.service)))?;
        if input.secret.trim().is_empty() {
            return Err(EngineError::Invalid(format!(
                "{} is required",
                info.secret_label
            )));
        }
        if info.login_label.is_some() && input.login.trim().is_empty() {
            return Err(EngineError::Invalid(format!(
                "{} is required",
                info.login_label.unwrap_or("login")
            )));
        }
        let enc = e.vault.encrypt(input.secret.trim());
        let id = acc::create(
            &e.db,
            &input.service,
            input.login.trim(),
            &enc,
            input.priority,
        )
        .await?;
        let msg = format!("{} account {} added", input.service, input.login.trim());
        e.log(None, LogLevel::Info, &msg).await;
        e.emit_account(&id).await;
        check_in_background(e, &id);
        self.account(&id).await
    }

    pub async fn account(&self, id: &str) -> Result<Account, EngineError> {
        acc::get(&self.inner.db, id)
            .await?
            .ok_or(EngineError::NotFound)
    }

    pub async fn update_account(
        &self,
        id: &str,
        patch: AccountPatch,
    ) -> Result<Account, EngineError> {
        let e = &self.inner;
        let enc = patch
            .secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| e.vault.encrypt(s));
        let creds_changed = patch.login.is_some() || enc.is_some();
        let update = AccountUpdate {
            login: patch.login.as_deref().map(str::trim),
            secret_enc: enc.as_deref(),
            enabled: patch.enabled,
            priority: patch.priority,
        };
        if !acc::update(&e.db, id, update).await? {
            return Err(EngineError::NotFound);
        }
        let mut what = Vec::new();
        if let Some(on) = patch.enabled {
            what.push(if on { "enabled" } else { "disabled" }.to_string());
        }
        if let Some(p) = patch.priority {
            what.push(format!("priority {p}"));
        }
        if creds_changed {
            what.push("new login details".into());
        }
        if !what.is_empty()
            && let Ok(Some(a)) = acc::get(&e.db, id).await
        {
            let msg = format!("{} account {}: {}", a.service, a.login, what.join(", "));
            e.log(None, LogLevel::Info, &msg).await;
        }
        e.emit_account(id).await;
        if creds_changed {
            check_in_background(e, id);
        }
        e.wake();
        self.account(id).await
    }

    pub async fn remove_account(&self, id: &str) -> Result<(), EngineError> {
        let a = self.account(id).await?;
        if !acc::delete(&self.inner.db, id).await? {
            return Err(EngineError::NotFound);
        }
        let msg = format!("{} account {} removed", a.service, a.login);
        self.inner.log(None, LogLevel::Info, &msg).await;
        self.inner
            .emit_removed(Event::AccountRemoved { id: id.to_string() })
            .await;
        Ok(())
    }

    /// Starts a check; the result arrives as an `account` event.
    pub async fn check_account(&self, id: &str) -> Result<Account, EngineError> {
        let a = self.account(id).await?;
        check_in_background(&self.inner, id);
        Ok(a)
    }
}

/// Logging in waits on the hoster, so it runs in its own task: clients get `AccountChecking`
/// now and the account once the check is stored.
fn check_in_background(e: &Arc<Inner>, id: &str) {
    e.bus.send(Event::AccountChecking { id: id.to_string() });
    let (e, id) = (e.clone(), id.to_string());
    tokio::spawn(async move {
        if let Err(err) = check(&e, &id, true).await {
            tracing::warn!(account = id, "account check: {err}");
        }
        e.wake();
    });
}

/// Logs in with the account, stores what the service reports and announces it. The result is
/// logged when asked for (`verbose`) or when it changed: routine checks every few minutes
/// would bury everything else.
pub(crate) async fn check(e: &Inner, id: &str, verbose: bool) -> sqlx::Result<()> {
    let before = acc::get(&e.db, id).await?;
    let res = login(e, id).await;
    if let (Some(b), Ok(Some(a))) = (before, acc::get(&e.db, id).await)
        && (verbose || a.status != b.status || a.status_message != b.status_message)
    {
        let level = match a.status {
            AccountStatus::Ok => LogLevel::Info,
            _ => LogLevel::Warn,
        };
        e.log(None, level, &describe(&a)).await;
    }
    e.emit_account(id).await;
    res
}

/// "ddownload account me: ok, premium until 2027-03-01, 1.2 TiB left"
fn describe(a: &Account) -> String {
    let mut parts = vec![format!("{:?}", a.status).to_lowercase()];
    if a.premium
        && let Some(t) = a.expires_at
    {
        parts.push(format!("premium until {}", crate::engine::human::date(t)));
    }
    if let Some(t) = a.traffic_left {
        parts.push(format!(
            "{} left",
            crate::engine::human::bytes(t.max(0) as u64)
        ));
    }
    parts.extend(a.status_message.clone());
    format!("{} account {}: {}", a.service, a.login, parts.join(", "))
}

async fn login(e: &Inner, id: &str) -> sqlx::Result<()> {
    let Some(a) = acc::get(&e.db, id).await? else {
        return Ok(());
    };
    let Some(used) = acc::login(&e.db, id).await? else {
        return Ok(());
    };
    let secret = match e.vault.decrypt(&used.secret_enc) {
        Ok(s) => s,
        Err(err) => return acc::set_invalid(&e.db, id, &used, &err.to_string()).await,
    };
    let creds = holsdir_hosters::Credentials {
        account_id: id.to_string(),
        login: used.login.clone(),
        secret,
    };
    // Hand the plugin what it saved for this account (e.g. an API token).
    let hoster = e.registry.hoster(&a.service);
    let saved = acc::plugin_state(&e.db, id)
        .await?
        .and_then(|enc| e.vault.decrypt(&enc).ok());
    if let Some(h) = &hoster {
        h.restore_state(id, saved.as_deref());
    }
    let fut = async {
        match &hoster {
            Some(h) => h.account_info(&e.ctx, &creds).await,
            None => Err(HostError::PluginBroken(format!(
                "no plugin for {}",
                a.service
            ))),
        }
    };
    let result = tokio::time::timeout(Duration::from_secs(45), fut)
        .await
        .unwrap_or_else(|_| Err(HostError::Temporary("account check timed out".into())));
    if let Some(h) = &hoster {
        let state = h.state(id);
        if state != saved {
            let enc = state.map(|s| e.vault.encrypt(&s));
            acc::set_plugin_state(&e.db, id, &used, enc.as_deref()).await?;
        }
    }
    let now = crate::db::now();
    let (status, message, unavailable_until, info) = match result {
        Ok(info) if info.premium => (AccountStatus::Ok, None, None, info),
        Ok(info) => (
            AccountStatus::Expired,
            Some("no active premium".to_string()),
            None,
            info,
        ),
        Err(HostError::AuthFailed(msg)) => (AccountStatus::Invalid, Some(msg), None, previous(&a)),
        Err(HostError::AccountUnavailable { secs, reason }) => (
            AccountStatus::Unavailable,
            Some(reason),
            Some(now + secs as i64),
            previous(&a),
        ),
        Err(err) => {
            let msg = format!("check failed: {err}");
            return acc::set_check_failed(&e.db, id, &used, &msg).await;
        }
    };
    let stored = acc::set_state(
        &e.db,
        id,
        &used,
        CheckResult {
            status,
            message: message.as_deref(),
            premium: info.premium,
            expires_at: info.expires_at,
            traffic_left: info.traffic_left,
            unavailable_until,
        },
    )
    .await?;
    let more_traffic = match (a.traffic_left, info.traffic_left) {
        (Some(old), Some(new)) => new > old,
        (Some(_), None) => true,
        (None, _) => false,
    };
    if stored && status == AccountStatus::Ok {
        let better = a.status != AccountStatus::Ok || more_traffic;
        retry_account_failures(e, &a.service, better).await?;
    }
    Ok(())
}

/// An account works: restarts files that failed for lack of one. `better`: it didn't work (or
/// had less traffic) before, so files with any other account trouble get another try too.
async fn retry_account_failures(e: &Inner, service: &str, better: bool) -> sqlx::Result<()> {
    let mut n = 0;
    for f in crate::db::packages::failed_or_waiting_files(&e.db).await? {
        if f.hoster == service
            && f.error.as_deref().is_some_and(|err| {
                err.contains(router::NO_ACCOUNT) || (better && router::account_error(err))
            })
            && crate::db::packages::requeue_file(&e.db, &f.id).await?
        {
            e.emit_file(&f.id).await;
            n += 1;
        }
    }
    if n > 0 {
        e.log(
            None,
            LogLevel::Info,
            &format!("{service} account works again: restarted {n} file(s)"),
        )
        .await;
        e.wake();
    }
    Ok(())
}

fn previous(a: &Account) -> AccountInfo {
    AccountInfo {
        premium: a.premium,
        expires_at: a.expires_at,
        traffic_left: a.traffic_left,
    }
}

/// Re-checks stale accounts every few minutes until the engine is dropped.
pub(crate) async fn check_loop(engine: Weak<Inner>) {
    loop {
        tokio::time::sleep(Duration::from_secs(10 * 60)).await;
        let Some(e) = engine.upgrade() else { return };
        // Hosters with files waiting or failed because no account could serve them.
        let blocked: HashSet<String> = crate::db::packages::failed_or_waiting_files(&e.db)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|f| {
                f.error
                    .as_deref()
                    .is_some_and(crate::engine::router::account_error)
            })
            .map(|f| f.hoster)
            .collect();
        let now = crate::db::now();
        let stale = acc::list(&e.db)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|a| {
                let needed = a.status == AccountStatus::Unavailable || blocked.contains(&a.service);
                let max_age = if needed {
                    RECHECK_BLOCKED
                } else {
                    RECHECK_AFTER
                };
                a.enabled && a.checked_at.is_none_or(|t| now - t > max_age)
            })
            .collect::<Vec<_>>();
        for a in stale {
            e.bus.send(Event::AccountChecking { id: a.id.clone() });
            if let Err(err) = check(&e, &a.id, false).await {
                tracing::warn!(account = a.id, "account check: {err}");
            }
        }
    }
}
