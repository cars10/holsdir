//! Account routing, staging and DLC intake with fake plugins that point at the test server.

mod support;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use holsdir::Settings;
use holsdir::db::accounts::AccountStatus;
use holsdir::db::vault::Vault;
use holsdir::engine::{AccountInput, AccountPatch, Engine, EngineConfig, Intake};
use holsdir::events::{Bus, Event};
use holsdir::model::{FileStatus, PackageView};
use holsdir_hosters::{
    AccountInfo, Credentials, Ctx, DirectLink, FileInfo, HostError, HostResult, Hoster, Limits,
    Registry, ServiceInfo,
};
use support::server;

/// Links look like `https://fake.host/<size>/<name>`; resolving maps them to the test server.
struct FakeHoster {
    base: String,
    free: Result<(), HostError>,
    free_calls: Arc<AtomicU32>,
}

impl FakeHoster {
    fn direct(&self, url: &str) -> DirectLink {
        let path = url.trim_start_matches("https://fake.host/");
        // Names with "once" get a link the server answers only once.
        if path.contains("once") {
            // Every resolve hands out a new link.
            let n = self.free_calls.load(Ordering::SeqCst);
            let query = match path {
                p if p.contains("used") => "status=410".into(),
                p if p.contains("page") => "page=1".into(),
                p if p.contains("drop") => format!("once={n}&drop=1500000"),
                p if p.contains("norange") => format!("once={n}&norange=1&rate=2000000"),
                _ => format!("once={n}"),
            };
            let mut d = DirectLink::new(format!("{}/file/{path}?{query}", self.base), 0);
            d.single_use = true;
            return d;
        }
        DirectLink::new(format!("{}/file/{path}", self.base), 0)
    }
}

#[async_trait]
impl Hoster for FakeHoster {
    fn info(&self) -> ServiceInfo {
        ServiceInfo {
            id: "fake",
            name: "Fake",
            site: None,
            login_label: Some("User"),
            secret_label: "Password",
            secret_help: None,
            supports_free: self.free.is_ok()
                || matches!(
                    self.free,
                    Err(HostError::IpBlocked { .. } | HostError::PluginBroken(_))
                ),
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
            "good" | "flaky" | "paused" => Ok(AccountInfo {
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
            Some("paused") => Err(HostError::AccountUnavailable {
                secs: 120,
                reason: "session rejected".into(),
            }),
            Some(_) => Err(HostError::AuthFailed("session rejected".into())),
            None => {
                let calls = self.free_calls.fetch_add(1, Ordering::SeqCst);
                // The link after the first one has to be waited for.
                if calls == 1 && url.contains("wait") {
                    return Err(HostError::Wait {
                        secs: 1,
                        reason: "countdown".into(),
                    });
                }
                // Longer than the scheduler takes to save the progress of running files.
                if calls == 1 && url.contains("slow") {
                    tokio::time::sleep(Duration::from_secs(4)).await;
                }
                self.free.clone().map(|_| self.direct(url))
            }
        }
    }
}

struct Env {
    dir: PathBuf,
    engine: Engine,
    free_calls: Arc<AtomicU32>,
    stats: Arc<server::Stats>,
}

impl Env {
    async fn new(name: &str, free: Result<(), HostError>, dlc_service: &str) -> (Self, String) {
        let (addr, stats) = server::spawn().await;
        let base = format!("http://{addr}");
        let dir =
            std::env::temp_dir().join(format!("holsdir-routing-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = holsdir::db::connect(&dir.join("data")).await.unwrap();
        let free_calls = Arc::new(AtomicU32::new(0));
        let registry = Registry {
            hosters: vec![Arc::new(FakeHoster {
                base: base.clone(),
                free,
                free_calls: free_calls.clone(),
            })],
            crawlers: vec![],
        };
        let mut cfg = EngineConfig::new(dir.join("downloads"), Vault::from_key(&[2; 32]));
        cfg.registry = registry;
        cfg.dlc_service = dlc_service.into();
        // Fake bytes named like archives: nothing to extract.
        cfg.sevenzip = None;
        let engine = Engine::start(db, Bus::new(), cfg).await.unwrap();
        let env = Self {
            dir,
            engine,
            free_calls,
            stats,
        };
        (env, base)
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
async fn rejected_account_falls_back_to_free_mode() {
    let (env, _) = Env::new("fallback", Ok(()), "").await;
    // Passes the account check, then fails at download time.
    let flaky = env.account("fake", "flaky").await;
    let p = env
        .add(&["https://fake.host/2000000/a.rar"], true)
        .await
        .remove(0);
    let p = env.wait(&p.id, |p| p.finished_at.is_some()).await;
    assert_eq!(p.files[0].route.as_deref(), Some("free"));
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
            .contains("needs a premium account"),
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
    // The login check runs in the background; route only once it has stored the traffic left.
    let deadline = Instant::now() + Duration::from_secs(10);
    while env.engine.account(&id).await.unwrap().status != AccountStatus::Ok {
        assert!(Instant::now() < deadline, "account check never finished");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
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
async fn files_wait_for_a_paused_account() {
    let (env, _) = Env::new("paused", Err(HostError::CaptchaRequired), "").await;
    let id = env.account("fake", "paused").await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while env.engine.account(&id).await.unwrap().status != AccountStatus::Ok {
        assert!(Instant::now() < deadline, "account check never finished");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The first file gets the account paused, the second finds it paused already.
    for url in ["https://fake.host/100/x.bin", "https://fake.host/100/y.bin"] {
        let p = env.add(&[url], true).await.remove(0);
        let p = env
            .wait(&p.id, |p| {
                matches!(p.files[0].status, FileStatus::Waiting | FileStatus::Failed)
            })
            .await;
        let f = &p.files[0];
        assert_eq!(f.status, FileStatus::Waiting, "{:?}", f.error);
        assert!(f.retry_at.unwrap() <= holsdir::db::now() + 120);
    }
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

    // Retried by hand: asks the hoster again right away instead of sitting out the block.
    assert_eq!(env.free_calls.load(Ordering::SeqCst), 1);
    env.engine.resume_link(&f.id).await.unwrap();
    env.wait(&p.id, |p| {
        env.free_calls.load(Ordering::SeqCst) == 2 && p.files[0].status == FileStatus::Waiting
    })
    .await;
}

/// The free limit holds for the whole hoster: the other links wait it out without asking it.
#[tokio::test]
async fn free_mode_ip_block_leaves_other_links_queued() {
    let (env, _) = Env::new("freeblockall", Err(HostError::IpBlocked { secs: 120 }), "").await;
    let urls = [
        "https://fake.host/100/x.part1.rar",
        "https://fake.host/100/x.part2.rar",
    ];
    // One free download at a time, as 1fichier allows.
    let mut s = env.engine.settings();
    s.hosters.insert(
        "fake".into(),
        holsdir::settings::HosterLimits {
            max_parallel: Some(1),
            speed_limit_kib: None,
        },
    );
    env.engine.update_settings(s).await.unwrap();
    let p = env.add(&urls, true).await.remove(0);
    env.wait(&p.id, |p| {
        p.files.iter().any(|f| f.status == FileStatus::Waiting)
    })
    .await;
    // Room for the scheduler to (wrongly) start the next link.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let p = env.wait(&p.id, |_| true).await;
    assert!(
        p.files
            .iter()
            .all(|f| f.status == FileStatus::Waiting && f.error.is_some() && f.retries == 0),
        "{:?}",
        p.files
    );
    assert_eq!(env.free_calls.load(Ordering::SeqCst), 1);

    // Paused and started again: back to waiting with the reason, not a silent "queued".
    env.engine.pause_package(&p.id).await.unwrap();
    env.engine.resume_package(&p.id).await.unwrap();
    env.wait(&p.id, |p| {
        p.files
            .iter()
            .all(|f| f.status == FileStatus::Waiting && f.error.is_some())
    })
    .await;
    assert_eq!(env.free_calls.load(Ordering::SeqCst), 1);
}

/// An unknown page is usually a passing notice: it must not fail the whole queue for good.
#[tokio::test]
async fn unknown_answer_is_retried() {
    let broken = Err(HostError::PluginBroken("busy".into()));
    let (env, _) = Env::new("unknown", broken, "").await;
    let p = env
        .add(&["https://fake.host/100/x.bin"], true)
        .await
        .remove(0);
    let p = env.wait(&p.id, |p| p.files[0].error.is_some()).await;
    let f = &p.files[0];
    assert_eq!((f.status, f.retries), (FileStatus::Waiting, 1));
}

/// A used-up link or an error page in place of the file says nothing about the file itself.
#[tokio::test]
async fn bad_single_use_answers_are_retried() {
    let (env, _) = Env::new("singleuse", Ok(()), "").await;
    for (name, error) in [("once-used.rar", "410"), ("once-page.rar", "web page")] {
        let p = env
            .add(&[&format!("https://fake.host/100/{name}")], true)
            .await
            .remove(0);
        let p = env.wait(&p.id, |p| p.files[0].error.is_some()).await;
        let f = &p.files[0];
        assert_eq!((f.status, f.retries), (FileStatus::Waiting, 1), "{name}");
        assert!(f.error.as_ref().unwrap().contains(error), "{:?}", f.error);
    }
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
async fn missing_files_wait_for_a_decision() {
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
    let settled = |p: &PackageView| {
        p.files[0].status == FileStatus::Done && p.files[1].status == FileStatus::Offline
    };
    let p = env.wait(&p.id, settled).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let now = env.engine.package(&p.id).await.unwrap();
    assert!(now.finished_at.is_none(), "must not finish on its own");

    env.engine.finish_package(&p.id).await.unwrap();
    let p = env.engine.package(&p.id).await.unwrap();
    assert!(p.finished_at.is_some());
    assert!(
        env.engine.recheck_links(&p.id).await.is_err(),
        "a finished package must not start downloading again"
    );
}

/// A dead link gets a URL from a mirror; only that file downloads again.
#[tokio::test]
async fn dead_link_is_replaced() {
    let (env, _) = Env::new("replace", Ok(()), "").await;
    let intake = Intake {
        urls: vec![
            "https://fake.host/1000/a.bin".into(),
            "https://fake.host/10/b-gone.bin".into(),
        ],
        name: Some("Mirror".into()),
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
    let p = env
        .wait(&p.id, |p| {
            p.files[0].status == FileStatus::Done && p.files[1].status == FileStatus::Offline
        })
        .await;
    let good = "https://fake.host/2000/b.bin";
    let (a, b) = (&p.files[0].id, &p.files[1].id);
    assert!(
        env.engine.replace_link(a, good).await.is_err(),
        "a downloaded file stays"
    );
    assert!(env.engine.replace_link(b, "no link").await.is_err());
    env.engine.replace_link(b, good).await.unwrap();
    let p = env.wait(&p.id, |p| p.finished_at.is_some()).await;
    assert_eq!(p.files[1].url, good);
    assert_eq!(p.files[1].size, Some(2000));
}

/// The same file from two mirrors, one of them dead: removing the dead link keeps the download.
#[tokio::test]
async fn removing_a_dead_mirror_keeps_the_file() {
    let (env, _) = Env::new("deadmirror", Ok(()), "").await;
    let intake = Intake {
        urls: vec![
            "https://fake.host/1000/a.bin".into(),
            "https://fake.host/1000/a.bin?status=404".into(),
        ],
        name: Some("Twice".into()),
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
    let p = env
        .wait(&p.id, |p| {
            p.files[0].status == FileStatus::Done && p.files[1].status == FileStatus::Offline
        })
        .await;
    // As the mirror's link check would have named it.
    let db = holsdir::db::connect(&env.dir.join("data")).await.unwrap();
    sqlx::query("UPDATE files SET name = 'a.bin' WHERE id = ?")
        .bind(&p.files[1].id)
        .execute(&db)
        .await
        .unwrap();
    env.engine.remove_link(&p.files[1].id).await.unwrap();
    let p = env.wait(&p.id, |p| p.finished_at.is_some()).await;
    assert!(
        std::path::Path::new(&p.download_path.unwrap())
            .join("a.bin")
            .is_file()
    );
}

/// Before the package starts, a replaced link is checked but not downloaded.
#[tokio::test]
async fn staged_link_is_replaced() {
    let (env, _) = Env::new("replacestaged", Ok(()), "").await;
    let p = env
        .add(&["https://fake.host/10/b-gone.bin"], false)
        .await
        .remove(0);
    let p = env
        .wait(&p.id, |p| p.files[0].status == FileStatus::Offline)
        .await;
    let good = "https://fake.host/2000/b.bin";
    // The check may hold the link for a moment after storing its result.
    tokio::time::sleep(Duration::from_millis(100)).await;
    env.engine.replace_link(&p.files[0].id, good).await.unwrap();
    let p = env.wait(&p.id, |p| p.files[0].online == Some(true)).await;
    let f = &p.files[0];
    assert!(p.staged);
    assert_eq!(
        (f.url.as_str(), f.name.as_str(), f.status),
        (good, "b.bin", FileStatus::Queued)
    );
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
async fn single_use_link_is_not_probed() {
    let (env, _) = Env::new("once", Ok(()), "").await;
    let p = env
        .add(&["https://fake.host/3000000/once.bin"], true)
        .await
        .remove(0);
    let p = env.wait(&p.id, |p| p.finished_at.is_some()).await;
    assert_eq!(p.files[0].status, FileStatus::Done, "{:?}", p.files[0]);
    let got = std::fs::read(env.dir.join("downloads/once/once.bin")).unwrap();
    assert_eq!(got, support::server::pattern(0..3_000_000));
}

/// A dropped free download goes on with the next link where it stopped: starting over would
/// cost the hoster's slot again for bytes that are on disk already.
#[tokio::test]
async fn single_use_link_resumes_after_a_drop() {
    let (env, _) = Env::new("oncedrop", Ok(()), "").await;
    let p = env
        .add(&["https://fake.host/3000000/once-drop.bin"], true)
        .await
        .remove(0);
    let p = env
        .wait(&p.id, |p| p.files[0].status == FileStatus::Waiting)
        .await;
    assert!(p.files[0].bytes_done >= 1 << 20, "{:?}", p.files[0]);
    env.engine.resume_link(&p.files[0].id).await.unwrap();
    env.wait(&p.id, |p| p.finished_at.is_some()).await;
    assert_eq!(env.free_calls.load(Ordering::SeqCst), 2);
    let served = env.stats.bytes_served.load(Ordering::SeqCst);
    assert!(served < 4_000_000, "started over: {served} bytes served");
    let got = std::fs::read(env.dir.join("downloads/once-drop/once-drop.bin")).unwrap();
    assert_eq!(got, support::server::pattern(0..3_000_000));
}

/// Paused, then resumed on a server that ignores ranges: the whole file again, not the start
/// of it written behind what was there.
/// Until there is a new link nothing is known to have changed: what is on disk stays recorded
/// while the hoster makes us wait for one, or the free slot goes to bytes we already have.
#[tokio::test]
async fn progress_survives_waiting_for_a_link() {
    for name in ["once-wait-drop.bin", "once-slow-drop.bin"] {
        let (env, _) = Env::new(name, Ok(()), "").await;
        // The connection drops after 1.5 MB. The test server drops once per name, so every
        // later request for the same link gets 410: the rest needs a second link.
        let url = format!("https://fake.host/3000000/{name}");
        let p = env.add(&[&url], true).await.remove(0);
        env.wait(&p.id, |p| p.finished_at.is_some()).await;
        assert!(env.free_calls.load(Ordering::SeqCst) >= 2, "{name}");
        let served = env.stats.bytes_served.load(Ordering::SeqCst);
        assert!(served < 3_200_000, "{name}: downloaded again: {served}");
        let file = std::fs::read(
            env.dir
                .join("downloads")
                .join(name.trim_end_matches(".bin"))
                .join(name),
        );
        assert_eq!(file.unwrap(), server::pattern(0..3_000_000), "{name}");
    }
}

#[tokio::test]
async fn single_use_link_without_ranges_starts_over() {
    let (env, _) = Env::new("oncenorange", Ok(()), "").await;
    let p = env
        .add(&["https://fake.host/3000000/once-norange.bin"], true)
        .await
        .remove(0);
    let deadline = Instant::now() + Duration::from_secs(10);
    while env.stats.bytes_served.load(Ordering::SeqCst) < 1_500_000 {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    env.engine.pause_package(&p.id).await.unwrap();
    let paused = env.engine.package(&p.id).await.unwrap();
    assert!(paused.files[0].bytes_done > 0, "{:?}", paused.files[0]);
    env.engine.resume_package(&p.id).await.unwrap();
    env.wait(&p.id, |p| p.finished_at.is_some()).await;
    let got = std::fs::read(env.dir.join("downloads/once-norange/once-norange.bin")).unwrap();
    assert_eq!(got, support::server::pattern(0..3_000_000));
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
    assert!(
        env.engine.passwords().await.unwrap().is_empty(),
        "only saved once it opened an archive"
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
