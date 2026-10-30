//! Live canary against the real services. Ignored by default; run with
//!
//!   cargo test -p holsdir-hosters --test live -- --ignored --nocapture
//!
//! Credentials come from the environment or a `.env.test` file in the repo root (gitignored):
//!
//!   HOLSDIR_LIVE_RAPIDGATOR=email:password      HOLSDIR_LIVE_RAPIDGATOR_URL=https://rapidgator.net/file/...
//!   HOLSDIR_LIVE_1FICHIER_KEY=apikey            HOLSDIR_LIVE_1FICHIER_URL=https://1fichier.com/?...
//!   HOLSDIR_LIVE_NITROFLARE=email:premiumkey    HOLSDIR_LIVE_NITROFLARE_URL=https://nitroflare.com/view/...
//!   HOLSDIR_LIVE_DDOWNLOAD=user:password        HOLSDIR_LIVE_DDOWNLOAD_URL=https://ddownload.com/...
//!   HOLSDIR_LIVE_REALDEBRID_TOKEN=token          (uses the hoster URLs above)
//!
//! A service without credentials is skipped, not failed. Use small, permanent test files.

use std::collections::HashMap;
use std::sync::LazyLock;

use holsdir_hosters::plugins::{Ddownload, Nitroflare, OneFichier, Rapidgator, RealDebrid};
use holsdir_hosters::{Credentials, Ctx, Debrid, DirectLink, Hoster};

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

async fn hoster_canary(name: &str, h: &dyn Hoster, creds: Option<Credentials>, url_key: &str) {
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
async fn live_rapidgator() {
    hoster_canary(
        "rapidgator",
        &Rapidgator::default(),
        login_pair("HOLSDIR_LIVE_RAPIDGATOR"),
        "HOLSDIR_LIVE_RAPIDGATOR_URL",
    )
    .await;
}

#[tokio::test]
#[ignore]
async fn live_1fichier() {
    let creds = var("HOLSDIR_LIVE_1FICHIER_KEY").map(|k| Credentials {
        account_id: "1".into(),
        login: String::new(),
        secret: k,
    });
    hoster_canary(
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
async fn live_nitroflare() {
    hoster_canary(
        "nitroflare",
        &Nitroflare::default(),
        login_pair("HOLSDIR_LIVE_NITROFLARE"),
        "HOLSDIR_LIVE_NITROFLARE_URL",
    )
    .await;
}

#[tokio::test]
#[ignore]
async fn live_ddownload() {
    hoster_canary(
        "ddownload",
        &Ddownload::default(),
        login_pair("HOLSDIR_LIVE_DDOWNLOAD"),
        "HOLSDIR_LIVE_DDOWNLOAD_URL",
    )
    .await;
}

#[tokio::test]
#[ignore]
async fn live_realdebrid() {
    let Some(token) = var("HOLSDIR_LIVE_REALDEBRID_TOKEN") else {
        eprintln!("skip realdebrid: no token");
        return;
    };
    let rd = RealDebrid::default();
    let ctx = Ctx::new();
    let creds = Credentials {
        account_id: "1".into(),
        login: String::new(),
        secret: token,
    };
    assert!(
        rd.account_info(&ctx, &creds)
            .await
            .expect("account info")
            .premium
    );
    let domains = rd.supported_domains(&ctx, &creds).await.expect("domains");
    assert!(
        domains.iter().any(|d| d == "rapidgator.net"),
        "unexpected host list"
    );
    for key in [
        "HOLSDIR_LIVE_RAPIDGATOR_URL",
        "HOLSDIR_LIVE_1FICHIER_URL",
        "HOLSDIR_LIVE_NITROFLARE_URL",
    ] {
        if let Some(url) = var(key) {
            let link = rd
                .resolve(&ctx, &url, &creds, None)
                .await
                .expect("unrestrict");
            assert_serves(&link).await;
            eprintln!("realdebrid: {key} ok");
        }
    }
}
