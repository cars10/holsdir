//! Live tests against the real services, run manually. Ignored by default; run with
//!
//!   cargo test -p holsdir-hosters --test live -- --ignored --nocapture
//!
//! Credentials come from the environment or a `.env.test` file in the repo root (gitignored):
//!
//!   HOLSDIR_LIVE_1FICHIER_KEY=apikey            HOLSDIR_LIVE_1FICHIER_URL=https://1fichier.com/?...
//!   HOLSDIR_LIVE_DDOWNLOAD=user:password        HOLSDIR_LIVE_DDOWNLOAD_URL=https://ddownload.com/...
//!
//! A service without credentials is skipped, not failed. Use small, permanent test files.

use std::collections::HashMap;
use std::sync::LazyLock;

use holsdir_hosters::plugins::{Ddownload, OneFichier};
use holsdir_hosters::{Credentials, Ctx, DirectLink, Hoster};

static ENV: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    let mut vars: HashMap<String, String> = std::env::vars().collect();
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env.test");
    if let Ok(text) = std::fs::read_to_string(file) {
        for line in text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            if let Some((k, v)) = line.split_once('=') {
                vars.entry(k.trim().to_string())
                    .or_insert_with(|| v.trim().trim_matches('"').to_string());
            }
        }
    }
    vars
});

fn var(key: &str) -> Option<String> {
    ENV.get(key).filter(|v| !v.is_empty()).cloned()
}

fn login_pair(key: &str) -> Option<Credentials> {
    let (login, secret) = var(key)?
        .split_once(':')
        .map(|(a, b)| (a.to_string(), b.to_string()))?;
    Some(Credentials {
        account_id: "1".into(),
        login,
        secret,
    })
}

/// The direct link must actually serve bytes.
async fn assert_serves(link: &DirectLink) {
    let req = link
        .headers
        .iter()
        .fold(reqwest::Client::new().get(&link.url), |r, (k, v)| {
            r.header(k, v)
        });
    let res = req
        .header("Range", "bytes=0-0")
        .send()
        .await
        .expect("direct link request");
    assert!(
        res.status().is_success(),
        "direct link answered {}",
        res.status()
    );
}

async fn check_hoster(name: &str, h: &dyn Hoster, creds: Option<Credentials>, url_key: &str) {
    let Some(url) = var(url_key) else {
        eprintln!("skip {name}: {url_key} not set");
        return;
    };
    let ctx = Ctx::new();
    let check = h
        .check(&ctx, std::slice::from_ref(&url))
        .await
        .remove(0)
        .expect("link check");
    assert_eq!(
        check.online,
        Some(true),
        "{name}: test file reported offline: {check:?}"
    );
    eprintln!("{name}: check ok: {check:?}");
    let Some(creds) = creds else {
        eprintln!("skip {name} account: no credentials");
        return;
    };
    let info = h.account_info(&ctx, &creds).await.expect("account info");
    assert!(info.premium, "{name}: account not premium: {info:?}");
    let link = h
        .resolve(&ctx, &url, Some(&creds), None)
        .await
        .expect("resolve");
    assert_serves(&link).await;
    eprintln!("{name}: premium download ok");
}

#[tokio::test]
#[ignore]
async fn live_1fichier() {
    let creds = var("HOLSDIR_LIVE_1FICHIER_KEY").map(|k| Credentials {
        account_id: "1".into(),
        login: String::new(),
        secret: k,
    });
    check_hoster(
        "1fichier",
        &OneFichier::default(),
        creds,
        "HOLSDIR_LIVE_1FICHIER_URL",
    )
    .await;
}

#[tokio::test]
#[ignore]
async fn live_1fichier_free() {
    let Some(url) = var("HOLSDIR_LIVE_1FICHIER_URL") else {
        return;
    };
    match OneFichier::default()
        .resolve(&Ctx::new(), &url, None, None)
        .await
    {
        Ok(link) => assert_serves(&link).await,
        // A free-mode wait from an earlier run is fine; a parse failure is not.
        Err(holsdir_hosters::HostError::IpBlocked { secs }) => {
            eprintln!("1fichier free: IP wait {secs}s (ok)")
        }
        Err(e) => panic!("1fichier free mode: {e}"),
    }
}

#[tokio::test]
#[ignore]
async fn live_ddownload() {
    check_hoster(
        "ddownload",
        &Ddownload::default(),
        login_pair("HOLSDIR_LIVE_DDOWNLOAD"),
        "HOLSDIR_LIVE_DDOWNLOAD_URL",
    )
    .await;
}

/// Decrypts a real container through JDownloader's key service.
/// `HOLSDIR_LIVE_DLC=/path/to/file.dlc`
#[tokio::test]
#[ignore]
async fn live_dlc() {
    let Some(path) = var("HOLSDIR_LIVE_DLC") else {
        eprintln!("skip dlc: HOLSDIR_LIVE_DLC not set");
        return;
    };
    let content = std::fs::read_to_string(&path).expect("read dlc");
    let packages =
        holsdir_hosters::dlc::decrypt(&Ctx::new(), holsdir_hosters::dlc::SERVICE_URL, &content)
            .await
            .expect("decrypt dlc");
    assert!(!packages.is_empty());
    let registry = holsdir_hosters::registry();
    for p in &packages {
        eprintln!("package {:?}: {} files", p.name, p.files.len());
        for f in &p.files {
            let hoster = registry
                .hoster_for(&f.url)
                .map(|h| h.info().id)
                .unwrap_or("-");
            eprintln!("  [{hoster}] {} {:?} {:?}", f.url, f.name, f.size);
        }
    }
}

/// Account info (app API, or the account page when the API wants app attestation).
/// Needs only HOLSDIR_LIVE_DDOWNLOAD=user:password.
#[tokio::test]
#[ignore]
async fn live_ddownload_account() {
    let Some(creds) = login_pair("HOLSDIR_LIVE_DDOWNLOAD") else {
        eprintln!("skip: HOLSDIR_LIVE_DDOWNLOAD not set");
        return;
    };
    let info = Ddownload::default()
        .account_info(&Ctx::new(), &creds)
        .await
        .expect("account info");
    eprintln!("ddownload account: {info:?}");
    assert!(info.expires_at.is_some(), "expiry not found");
    assert!(info.traffic_left.is_some(), "traffic not found");
}
