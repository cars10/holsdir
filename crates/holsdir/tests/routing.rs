//! Account routing, staging and DLC intake with fake plugins that point at the test server.

mod support;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use holsdir::Settings;
use holsdir::db::accounts::AccountStatus;
use holsdir::db::vault::Vault;
use holsdir::engine::{AccountInput, AccountPatch, Engine, EngineConfig, Intake};
use holsdir::events::{Bus, Event};
use holsdir::model::{FileStatus, PackageView};
use holsdir_hosters::{
    AccountInfo, Credentials, Ctx, Debrid, DirectLink, FileInfo, HostError, HostResult, Hoster,
    Limits, Registry, ServiceInfo, ServiceKind,
};
use support::server;

/// Links look like `https://fake.host/<size>/<name>`; resolving maps them to the test server.
struct FakeHoster {
    base: String,
    free: Result<(), HostError>,
}

impl FakeHoster {
    fn direct(&self, url: &str) -> DirectLink {
        let path = url.trim_start_matches("https://fake.host/");
        DirectLink::new(format!("{}/file/{path}", self.base), 0)
    }
}

#[async_trait]
impl Hoster for FakeHoster {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: "fake",
            name: "Fake",
            kind: ServiceKind::Hoster,
            login_label: Some("User"),
            secret_label: "Password",
            secret_help: None,
            supports_free: self.free.is_ok()
                || matches!(self.free, Err(HostError::IpBlocked { .. })),
        }
    }
    fn matches(&self, url: &str) -> bool {
        url.starts_with("https://fake.host/")
    }
    fn limits(&self, _premium: bool) -> Limits {
        Limits {
            max_parallel: 0,
            max_conns: 2,
        }
    }
    async fn check(&self, _ctx: &Ctx, urls: &[String]) -> Vec<HostResult<FileInfo>> {
        urls.iter()
            .map(|u| {
                let mut path = u.rsplit('/');
                let name = path.next().unwrap().to_string();
                Ok(FileInfo {
                    online: Some(!name.contains("gone")),
                    name: Some(name),
                    // https://fake.host/<size>/<name>
                    size: path.next().and_then(|s| s.parse().ok()),
                    md5: None,
                })
            })
            .collect()
    }
    async fn account_info(&self, _ctx: &Ctx, c: &Credentials) -> HostResult<AccountInfo> {
        match c.secret.as_str() {
            "good" | "flaky" => Ok(AccountInfo {
                premium: true,
                expires_at: None,
                traffic_left: None,
            }),
            "low" => Ok(AccountInfo {
                premium: true,
                expires_at: None,
                traffic_left: Some(1),
            }),
            _ => Err(HostError::AuthFailed("wrong password".into())),
        }
    }
    async fn resolve(
        &self,
        _ctx: &Ctx,
        url: &str,
        c: Option<&Credentials>,
        _p: Option<&str>,
    ) -> HostResult<DirectLink> {
        match c.map(|c| c.secret.as_str()) {
            Some("good") => Ok(self.direct(url)),
            Some(_) => Err(HostError::AuthFailed("session rejected".into())),
            None => self.free.clone().map(|_| self.direct(url)),
        }
    }
}

struct FakeDebrid {
    base: String,
}

#[async_trait]
impl Debrid for FakeDebrid {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: "fakedebrid",
            name: "Fake Debrid",
            kind: ServiceKind::Debrid,
            login_label: None,
            secret_label: "Token",
            secret_help: None,
            supports_free: false,
        }
    }
    async fn supported_domains(&self, _ctx: &Ctx, _c: &Credentials) -> HostResult<Vec<String>> {
        Ok(vec!["fake.host".into()])
    }
    async fn account_info(&self, _ctx: &Ctx, _c: &Credentials) -> HostResult<AccountInfo> {
        Ok(AccountInfo {
            premium: true,
            expires_at: None,
            traffic_left: None,
        })
    }
    async fn resolve(
        &self,
        _ctx: &Ctx,
        url: &str,
        _c: &Credentials,
        _p: Option<&str>,
    ) -> HostResult<DirectLink> {
        let path = url.trim_start_matches("https://fake.host/");
        Ok(DirectLink::new(format!("{}/file/{path}", self.base), 0))
    }
}

struct Env {
    dir: PathBuf,
    engine: Engine,
}

impl Env {
    async fn new(name: &str, free: Result<(), HostError>, dlc_service: &str) -> (Self, String) {
        let (addr, _) = server::spawn().await;
        let base = format!("http://{addr}");
        let dir =
            std::env::temp_dir().join(format!("holsdir-routing-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = holsdir::db::connect(&dir.join("data")).await.unwrap();
        let registry = Registry {
            hosters: vec![Arc::new(FakeHoster {
                base: base.clone(),
                free,
            })],
            crawlers: vec![],
            debrids: vec![Arc::new(FakeDebrid { base: base.clone() })],
        };
        let mut cfg = EngineConfig::new(dir.join("downloads"), Vault::from_key(&[2; 32]));
        cfg.registry = registry;
        cfg.dlc_service = dlc_service.into();
        // Fake bytes named like archives: nothing to extract.
        cfg.sevenzip = None;
        let engine = Engine::start(db, Bus::new(), cfg).await.unwrap();
        (Self { dir, engine }, base)
    }

    async fn account(&self, service: &str, secret: &str) -> String {
        let input = AccountInput {
            service: service.into(),
            login: "me".into(),
            secret: secret.into(),
            priority: 0,
        };
        self.engine.add_account(input).await.unwrap().id
    }

    async fn add(&self, urls: &[&str], autostart: bool) -> Vec<PackageView> {
        let intake = Intake {
            urls: urls.iter().map(|u| u.to_string()).collect(),
            autostart: Some(autostart),
            ..Default::default()
        };
        self.engine.add_links(intake).await.unwrap().packages
    }

    async fn wait(&self, id: &str, done: impl Fn(&PackageView) -> bool) -> PackageView {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let p = self.engine.package(id).await.unwrap();
            if done(&p) {
                return p;
            }
            assert!(Instant::now() < deadline, "timed out: {:?}", p.files);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn premium_account_is_used() {
    let (env, _) = Env::new("premium", Err(HostError::CaptchaRequired), "").await;
    env.account("fake", "good").await;
    let p = env
        .add(&["https://fake.host/3000000/movie.mkv"], true)
        .await
        .remove(0);
    let p = env.wait(&p.id, |p| p.finished_at.is_some()).await;
    assert_eq!(p.files[0].route.as_deref(), Some("fake"));
    assert!(env.dir.join("downloads/movie/movie.mkv").exists());
}

#[tokio::test]
async fn rejected_account_falls_back_to_debrid() {
    let (env, _) = Env::new("fallback", Err(HostError::CaptchaRequired), "").await;
    // Passes the account check, then fails at download time.
    let flaky = env.account("fake", "flaky").await;
    env.account("fakedebrid", "token").await;
    let p = env
        .add(&["https://fake.host/2000000/a.rar"], true)
        .await
        .remove(0);
    let p = env.wait(&p.id, |p| p.finished_at.is_some()).await;
    assert_eq!(p.files[0].route.as_deref(), Some("fakedebrid"));
    assert_eq!(
        env.engine.account(&flaky).await.unwrap().status,
        AccountStatus::Invalid
    );
}

#[tokio::test]
async fn invalid_account_is_flagged_on_add() {
    let (env, _) = Env::new("invalid", Err(HostError::CaptchaRequired), "").await;
    let mut events = env.engine.bus().subscribe();
    let id = env.account("fake", "wrong").await;
    // Adding replies before the login; the check is announced, then its result.
    let mut checking = false;
    let a = loop {
        let ev = tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .expect("no account event")
            .unwrap();
        match ev {
            Event::AccountChecking { id: c } if c == id => checking = true,
            Event::Account { account } if account.id == id && checking => break account,
            _ => {}
        }
    };
    assert_eq!(a.status, AccountStatus::Invalid);
    assert_eq!(a.status_message.as_deref(), Some("wrong password"));
}

#[tokio::test]
async fn no_route_explains_what_is_missing() {
    let (env, _) = Env::new("noroute", Err(HostError::CaptchaRequired), "").await;
    let p = env
        .add(&["https://fake.host/100/x.bin"], true)
        .await
        .remove(0);
    let p = env
        .wait(&p.id, |p| p.files[0].status == FileStatus::Failed)
        .await;
    assert!(
        p.files[0]
            .error
            .as_deref()
            .unwrap()
            .contains("needs a premium or debrid account"),
        "{:?}",
        p.files[0].error
    );
}

#[tokio::test]
async fn fixed_account_restarts_files_it_failed() {
    let (env, _) = Env::new("fixed", Err(HostError::CaptchaRequired), "").await;
    let id = env.account("fake", "wrong").await;
    let p = env
        .add(&["https://fake.host/100/x.bin"], true)
        .await
        .remove(0);
    env.wait(&p.id, |p| p.files[0].status == FileStatus::Failed)
        .await;

    let patch = AccountPatch {
        login: None,
        secret: Some("good".into()),
        enabled: None,
        priority: None,
    };
    env.engine.update_account(&id, patch).await.unwrap();
    let p = env.wait(&p.id, |p| p.finished_at.is_some()).await;
    assert_eq!(p.files[0].route.as_deref(), Some("fake"));
}

#[tokio::test]
async fn short_traffic_waits_until_refilled() {
    let (env, _) = Env::new("traffic", Err(HostError::CaptchaRequired), "").await;
    let id = env.account("fake", "low").await;
    let p = env
        .add(&["https://fake.host/100/x.bin"], true)
        .await
        .remove(0);
    let p = env
        .wait(&p.id, |p| p.files[0].status == FileStatus::Waiting)
        .await;
    let error = p.files[0].error.as_deref().unwrap_or_default();
    assert!(error.contains("account traffic"), "{error}");

    // The account check reports more traffic (here: unlimited): the file starts right away
    // instead of after its wait.
    let patch = AccountPatch {
        login: None,
        secret: Some("good".into()),
        enabled: None,
        priority: None,
    };
    env.engine.update_account(&id, patch).await.unwrap();
    let p = env.wait(&p.id, |p| p.finished_at.is_some()).await;
    assert_eq!(p.files[0].route.as_deref(), Some("fake"));
}

#[tokio::test]
async fn free_mode_ip_block_waits() {
    let (env, _) = Env::new("freeblock", Err(HostError::IpBlocked { secs: 120 }), "").await;
    let p = env
        .add(&["https://fake.host/100/x.bin"], true)
        .await
        .remove(0);
    let p = env
        .wait(&p.id, |p| p.files[0].status == FileStatus::Waiting)
        .await;
    let f = &p.files[0];
    assert_eq!(f.retries, 0, "a hoster wait is not a failed attempt");
    assert!(f.retry_at.unwrap() > holsdir::db::now() + 100);
}

#[tokio::test]
async fn staging_checks_and_confirms() {
    let (env, _) = Env::new("staging", Ok(()), "").await;
    let packages = env
        .add(
            &[
                "https://fake.host/1000000/Show.part1.rar",
                "https://fake.host/10/Show.part2-gone.rar",
                "https://fake.host/500/other.zip",
            ],
            false,
        )
        .await;
    assert_eq!(
        packages.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Show", "Show.part2-gone", "other"]
    );
    let show = &packages[0];
    assert!(show.staged);
    // Packages come back at once; links are checked in the background.
    env.wait(&show.id, |p| p.files[0].online == Some(true))
        .await;
    env.wait(&packages[1].id, |p| {
        p.files[0].status == FileStatus::Offline
    })
    .await;

    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        env.engine.package(&show.id).await.unwrap().files[0].status,
        FileStatus::Queued,
        "staged files must not start"
    );

    env.engine.confirm_package(&show.id, true).await.unwrap();
    env.wait(&show.id, |p| p.finished_at.is_some()).await;
    assert!(env.engine.confirm_package(&show.id, true).await.is_err());

    // Added without starting: waits paused in the list until resumed.
    let other = &packages[2];
    env.engine.confirm_package(&other.id, false).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let p = env.engine.package(&other.id).await.unwrap();
    assert!(!p.staged);
    assert_eq!(p.files[0].status, FileStatus::Paused);
    env.engine.resume_package(&other.id).await.unwrap();
    env.wait(&other.id, |p| p.finished_at.is_some()).await;
}

#[tokio::test]
async fn offline_files_dont_block_finishing() {
    let (env, _) = Env::new("offlineskip", Ok(()), "").await;
    let intake = Intake {
        urls: vec![
            "https://fake.host/1000/a.rar".into(),
            "https://fake.host/10/b-gone.rar".into(),
        ],
        name: Some("Mixed".into()),
        autostart: Some(true),
        ..Default::default()
    };
    let p = env
        .engine
        .add_links(intake)
        .await
        .unwrap()
        .packages
        .remove(0);
    let p = env.wait(&p.id, |p| p.finished_at.is_some()).await;
    assert_eq!(p.files[1].status, FileStatus::Offline);
}

#[tokio::test]
async fn rejects_unknown_hosts() {
    let (env, _) = Env::new("reject", Ok(()), "").await;
    let res = env
        .engine
        .add_links(Intake {
            text: Some("see https://unknown.example/x and https://fake.host/1/ok.bin".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(res.packages.len(), 1);
    assert_eq!(res.rejected.len(), 1);
    assert_eq!(res.rejected[0].url, "https://unknown.example/x");
}

#[tokio::test]
async fn dlc_import() {
    // A stand-in for JDownloader's key service.
    let (container, rc) = holsdir_hosters::dlc::testing::make_container(&[
        (
            "Season 1",
            &[
                "https://fake.host/100/s1.part1.rar",
                "https://fake.host/100/s1.part2.rar",
            ],
        ),
        ("Extras", &["https://fake.host/100/extras.zip"]),
    ]);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let service = format!("http://{}/service.php", listener.local_addr().unwrap());
    let app = axum::Router::new().route(
        "/service.php",
        axum::routing::get(move || async move { format!("<rc>{rc}</rc>") }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (env, _) = Env::new("dlc", Ok(()), &service).await;
    let res = env
        .engine
        .add_dlc(&container, None, (None, None))
        .await
        .unwrap();
    let names: Vec<_> = res
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p.files.len(), p.staged))
        .collect();
    assert_eq!(names, [("Season 1", 2, true), ("Extras", 1, true)]);
    assert!(
        env.engine
            .add_dlc("garbage", None, (None, None))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn plugin_connection_limit_applies() {
    let (env, _) = Env::new("conns", Ok(()), "").await;
    env.engine
        .update_settings(Settings {
            max_conns_per_file: 8,
            ..env.engine.settings()
        })
        .await
        .unwrap();
    let mut rx = env.engine.bus().subscribe();
    env.add(&["https://fake.host/40000000/big.bin?rate=4000000"], true)
        .await;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut max_seen = 0;
    while Instant::now() < deadline && max_seen == 0 {
        if let Ok(Ok(holsdir::events::Event::Progress(p))) =
            tokio::time::timeout(Duration::from_secs(2), rx.recv()).await
        {
            max_seen = p.files.iter().map(|f| f.connections).max().unwrap_or(0);
        }
    }
    assert_eq!(
        max_seen, 2,
        "FakeHoster allows 2 connections; settings allow 8"
    );
}

#[tokio::test]
async fn edit_staged_packages() {
    let (env, _) = Env::new("edit", Ok(()), "").await;
    let packages = env
        .add(
            &[
                "https://fake.host/100/Show.part1.rar",
                "https://fake.host/100/Show.part2.rar",
                "https://fake.host/100/Show.part3.rar",
                "https://fake.host/100/other.zip",
            ],
            false,
        )
        .await;
    let (show, other) = (&packages[0], &packages[1]);
    assert_eq!((show.name.as_str(), show.files.len()), ("Show", 3));

    // Rename and password; the folder follows the name while nothing is on disk.
    env.engine
        .rename_package(&show.id, "Renamed")
        .await
        .unwrap();
    env.engine.set_password(&show.id, Some("pw")).await.unwrap();
    let show = env.engine.package(&show.id).await.unwrap();
    assert_eq!(
        (show.dir_name.as_str(), show.password.as_deref()),
        ("Renamed", Some("pw"))
    );
    assert_eq!(
        env.engine.passwords().await.unwrap(),
        ["pw"],
        "joins the saved list"
    );
    env.engine
        .set_password(&show.id, Some(" pw "))
        .await
        .unwrap();
    assert_eq!(
        env.engine.passwords().await.unwrap(),
        ["pw"],
        "no duplicates"
    );

    // Split one link into a new package: it takes over the password.
    let part3 = show.files[2].id.clone();
    let split = env
        .engine
        .move_files(&[part3], None, Some("Split"))
        .await
        .unwrap();
    assert!(split.staged);
    assert_eq!(
        (split.files.len(), split.password.as_deref()),
        (1, Some("pw"))
    );
    assert_eq!(env.engine.package(&show.id).await.unwrap().files.len(), 2);

    // Merge: all of `other` into the renamed package; the emptied one goes away.
    let ids: Vec<String> = other.files.iter().map(|f| f.id.clone()).collect();
    let merged = env
        .engine
        .move_files(&ids, Some(&show.id), None)
        .await
        .unwrap();
    assert_eq!(merged.files.len(), 3);
    assert!(env.engine.package(&other.id).await.is_err());

    // Removing a package's last link removes the package.
    let last = split.files[0].id.clone();
    env.engine.remove_files(&[last]).await.unwrap();
    assert!(env.engine.package(&split.id).await.is_err());

    // Once started, links stay as they are.
    env.engine.confirm_package(&show.id, false).await.unwrap();
    let first = merged.files[0].id.clone();
    assert!(
        env.engine
            .remove_files(std::slice::from_ref(&first))
            .await
            .is_err()
    );
    assert!(
        env.engine
            .move_files(&[first], None, Some("x"))
            .await
            .is_err()
    );
    let unknown = "00000000-0000-7000-8000-000000000000".to_string();
    assert!(env.engine.remove_files(&[unknown]).await.is_err());
}

#[tokio::test]
async fn recheck_links() {
    let (env, _) = Env::new("recheck", Ok(()), "").await;
    let p = env
        .add(
            &[
                "https://fake.host/100/Pack.part1.rar",
                "https://fake.host/100/Pack.part2-gone.rar",
            ],
            false,
        )
        .await;
    let ids: Vec<String> = p
        .iter()
        .flat_map(|p| p.files.iter().map(|f| f.id.clone()))
        .collect();
    let merged = env
        .engine
        .move_files(&ids[1..], Some(&p[0].id), None)
        .await
        .unwrap();
    env.engine.recheck_links(&merged.id).await.unwrap();
    let want = [
        (Some(true), FileStatus::Queued),
        (Some(false), FileStatus::Offline),
    ];
    env.wait(&merged.id, |p| {
        p.files.iter().map(|f| (f.online, f.status)).eq(want)
    })
    .await;
}
