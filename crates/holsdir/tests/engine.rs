mod support;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use holsdir::Settings;
use holsdir::db::vault::Vault;
use holsdir::engine::{Engine, EngineConfig, Intake};
use holsdir::events::{Bus, Event};
use holsdir::model::{FileStatus, PackageView};
use holsdir_hosters::Registry;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use support::server;

const MB: u64 = 1 << 20;

struct Env {
    dir: PathBuf,
    db: SqlitePool,
}

impl Env {
    async fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("holsdir-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = holsdir::db::connect(&dir.join("data")).await.unwrap();
        Self { dir, db }
    }

    fn downloads(&self) -> PathBuf {
        self.dir.join("downloads")
    }

    /// An engine with the built-in plugins.
    async fn engine(&self) -> Engine {
        self.engine_with(holsdir_hosters::registry(), "").await
    }

    async fn engine_with(&self, registry: Registry, dlc_service: &str) -> Engine {
        let mut cfg = EngineConfig::new(self.downloads(), Vault::from_key(&[1; 32]));
        cfg.registry = registry;
        cfg.dlc_service = dlc_service.into();
        // Download tests serve made-up bytes; archive names among them aren't real archives.
        cfg.sevenzip = None;
        Engine::start(self.db.clone(), Bus::new(), cfg)
            .await
            .unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn add(engine: &Engine, url: String) -> PackageView {
    let res = engine
        .add_links(Intake {
            urls: vec![url],
            autostart: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(res.rejected.is_empty(), "{:?}", res.rejected);
    res.packages.into_iter().next().unwrap()
}

async fn wait_for(
    engine: &Engine,
    id: &str,
    secs: u64,
    done: impl Fn(&PackageView) -> bool,
) -> PackageView {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let p = engine.package(id).await.unwrap();
        if done(&p) {
            return p;
        }
        assert!(Instant::now() < deadline, "timed out; state: {:?}", p.files);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Waits for a live progress event showing at least `min` bytes (the DB is only updated every few seconds).
async fn wait_progress(rx: &mut tokio::sync::broadcast::Receiver<Event>, min: u64) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let ev = tokio::time::timeout_at(deadline.into(), rx.recv())
            .await
            .expect("no progress")
            .unwrap();
        if let Event::Progress(p) = ev
            && p.files.iter().any(|f| f.bytes_done as u64 >= min)
        {
            return;
        }
    }
}

fn finished(p: &PackageView) -> bool {
    p.finished_at.is_some()
}

fn assert_content(path: PathBuf, size: u64) {
    let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(data.len() as u64, size);
    assert_eq!(
        Sha256::digest(&data),
        Sha256::digest(server::pattern(0..size)),
        "content mismatch"
    );
}

#[tokio::test]
async fn ranged_multi_connection_download() {
    let env = Env::new("ranged").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let size = 20 * MB + 123;
    let p = add(&engine, format!("http://{addr}/file/{size}/data.part1.rar")).await;
    assert_eq!(p.name, "data");

    let p = wait_for(&engine, &p.id, 30, finished).await;
    let f = &p.files[0];
    assert_eq!(f.status, FileStatus::Done);
    assert_eq!(f.size, Some(size as i64));
    assert!(f.resumable);
    assert_content(env.downloads().join("data").join("data.part1.rar"), size);
    assert!(
        !env.downloads().join(".incomplete").exists(),
        "no .incomplete anymore"
    );
}

/// The story of a package, from adding to removing, stays in the log after it is gone.
#[tokio::test]
async fn log_tells_what_happened_to_a_package() {
    let env = Env::new("log").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let p = add(&engine, format!("http://{addr}/file/{}/story.bin", MB)).await;
    wait_for(&engine, &p.id, 30, finished).await;
    engine.remove_package(&p.id, true).await.unwrap();

    let filter = holsdir::db::log::Filter {
        package_id: Some(p.id.clone()),
        limit: 100,
        ..Default::default()
    };
    let log = engine.log(&filter).await.unwrap();
    let messages: Vec<&str> = log.iter().rev().map(|l| l.message.as_str()).collect();
    let dir = env.downloads().join("story");
    for want in [
        "added 1 link(s) (direct)".to_string(),
        format!("downloading into {}", dir.display()),
        "downloaded story.bin: 1.0 MiB".to_string(),
        format!("finished: {}", dir.display()),
        format!("removed; deleting {}", dir.display()),
    ] {
        assert!(
            messages.iter().any(|m| m.starts_with(&want)),
            "{want:?} missing in {messages:#?}"
        );
    }
    assert!(
        log.iter()
            .all(|l| l.package_name.as_deref() == Some("story"))
    );
}

#[tokio::test]
async fn no_range_server_streams_whole_file() {
    let env = Env::new("norange").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let size = 3 * MB + 7;
    let p = add(
        &engine,
        format!("http://{addr}/file/{size}/plain.bin?norange=1"),
    )
    .await;
    let p = wait_for(&engine, &p.id, 30, finished).await;
    assert!(!p.files[0].resumable);
    assert_content(env.downloads().join("plain").join("plain.bin"), size);
}

#[tokio::test]
async fn dropped_connection_is_retried() {
    let env = Env::new("drop").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let size = 12 * MB;
    let p = add(
        &engine,
        format!("http://{addr}/file/{size}/flaky.bin?drop=100000"),
    )
    .await;
    let p = wait_for(&engine, &p.id, 30, finished).await;
    assert_eq!(
        p.files[0].retries, 0,
        "chunk-level retry should absorb a single drop"
    );
    assert_content(env.downloads().join("flaky").join("flaky.bin"), size);
}

#[tokio::test]
async fn network_errors_never_give_up() {
    let env = Env::new("network").await;
    let (addr, _) = server::spawn().await;
    // A port nobody listens on: every attempt fails to connect.
    let dead = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let engine = env.engine().await;
    engine
        .update_settings(Settings {
            max_retries: 0,
            ..engine.settings()
        })
        .await
        .unwrap();

    let p = add(&engine, format!("http://{dead}/file/100/a.bin")).await;
    let p = wait_for(&engine, &p.id, 10, |p| {
        p.files[0].status == FileStatus::Waiting
    })
    .await;
    let error = p.files[0].error.as_deref().unwrap_or_default();
    assert!(error.contains("network"), "{error}");

    // A server error still uses up the retry budget.
    let p = add(&engine, format!("http://{addr}/file/100/b.bin?status=503")).await;
    wait_for(&engine, &p.id, 10, |p| {
        p.files[0].status == FileStatus::Failed
    })
    .await;
}

#[tokio::test]
async fn empty_file_is_an_error() {
    let env = Env::new("empty").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let settings = Settings {
        max_retries: 0,
        ..engine.settings()
    };
    engine.update_settings(settings).await.unwrap();
    let p = add(&engine, format!("http://{addr}/file/0/a.bin?norange=1")).await;
    let p = wait_for(&engine, &p.id, 10, |p| {
        p.files[0].status == FileStatus::Failed
    })
    .await;
    let error = p.files[0].error.as_deref().unwrap_or_default();
    assert!(error.contains("empty file"), "{error}");
    assert!(engine.finish_package(&p.id).await.is_err(), "nothing there");
}

/// A folder that can't be written holds files back, whatever the retry budget.
#[tokio::test]
async fn unwritable_folder_waits() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new("readonly").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let settings = Settings {
        max_retries: 0,
        ..engine.settings()
    };
    engine.update_settings(settings).await.unwrap();
    let mode =
        |m| std::fs::set_permissions(env.downloads(), std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    if std::fs::write(env.downloads().join("probe"), b"").is_ok() {
        eprintln!("skipping: running as root");
        return;
    }
    let p = add(&engine, format!("http://{addr}/file/100/a.bin")).await;
    let p = wait_for(&engine, &p.id, 10, |p| {
        p.files[0].status == FileStatus::Waiting
    })
    .await;
    let error = p.files[0].error.clone().unwrap_or_default();
    assert!(error.starts_with("can't write to"), "{error}");
    mode(0o755);
    wait_for(&engine, &p.id, 30, finished).await;
}

#[tokio::test]
async fn missing_file_goes_offline() {
    let env = Env::new("offline").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let p = add(
        &engine,
        format!("http://{addr}/file/10/gone.bin?status=404"),
    )
    .await;
    let p = wait_for(&engine, &p.id, 10, |p| {
        p.files[0].status == FileStatus::Offline
    })
    .await;
    // The link check finds it before any download starts.
    assert_eq!(p.files[0].online, Some(false));
}

#[tokio::test]
async fn resumes_after_restart() {
    let env = Env::new("resume").await;
    let (addr, stats) = server::spawn().await;
    let size = 24 * MB;
    // ~3 MB/s per connection, 4 connections: about two seconds in total.
    let url = format!("http://{addr}/file/{size}/big.bin?rate=3000000");

    let engine = env.engine().await;
    let mut rx = engine.bus().subscribe();
    let p = add(&engine, url).await;
    wait_progress(&mut rx, 4 * MB).await;
    engine.shutdown().await;

    let paused = engine.package(&p.id).await.unwrap();
    let saved = paused.files[0].bytes_done as u64;
    assert_eq!(paused.files[0].status, FileStatus::Queued);
    assert!(saved > MB && saved < size, "saved {saved}");
    let served_before = stats.bytes_served.load(Ordering::Relaxed);

    let engine = env.engine().await;
    wait_for(&engine, &p.id, 60, finished).await;
    assert_content(env.downloads().join("big").join("big.bin"), size);
    // The second run fetched only what was missing (plus in-flight bytes that hadn't been written).
    let refetched = stats.bytes_served.load(Ordering::Relaxed) - served_before;
    assert!(
        refetched < size - saved + 4 * MB,
        "refetched {refetched} of {size}, saved {saved}"
    );
}

#[tokio::test]
async fn speed_limit_applies() {
    let env = Env::new("limit").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    engine
        .update_settings(Settings {
            speed_limit_kib: 2048,
            ..engine.settings()
        })
        .await
        .unwrap();
    let size = 6 * MB;
    let start = Instant::now();
    let p = add(&engine, format!("http://{addr}/file/{size}/slow.bin")).await;
    wait_for(&engine, &p.id, 30, finished).await;
    let secs = start.elapsed().as_secs_f64();
    // 6 MiB at 2 MiB/s, minus a small initial burst.
    assert!(secs > 2.3, "finished in {secs:.2}s despite the limit");
}

#[tokio::test]
async fn pause_resume_and_remove() {
    let env = Env::new("pause").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let size = 16 * MB;
    let mut rx = engine.bus().subscribe();
    let p = add(
        &engine,
        format!("http://{addr}/file/{size}/p.bin?rate=2000000"),
    )
    .await;
    wait_progress(&mut rx, MB).await;

    engine.pause_package(&p.id).await.unwrap();
    let paused = engine.package(&p.id).await.unwrap();
    assert_eq!(paused.files[0].status, FileStatus::Paused);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        engine.package(&p.id).await.unwrap().files[0].status,
        FileStatus::Paused
    );

    engine.resume_package(&p.id).await.unwrap();
    wait_for(&engine, &p.id, 30, |p| {
        p.files[0].status == FileStatus::Downloading
    })
    .await;
    engine.remove_package(&p.id, true).await.unwrap();
    assert!(engine.package(&p.id).await.is_err());
    assert!(!env.downloads().join("p").exists());
}

#[tokio::test]
async fn parallel_limit_holds() {
    let env = Env::new("parallel").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    engine
        .update_settings(Settings {
            max_parallel_downloads: 2,
            ..engine.settings()
        })
        .await
        .unwrap();
    let mut ids: Vec<String> = Vec::new();
    for i in 0..4 {
        ids.push(
            add(
                &engine,
                format!("http://{addr}/file/{}/f{i}.bin?rate=2000000", 4 * MB),
            )
            .await
            .id,
        );
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let running = engine
        .packages()
        .await
        .unwrap()
        .iter()
        .filter(|p| p.files[0].status == FileStatus::Downloading)
        .count();
    assert_eq!(running, 2);
    for id in &ids {
        wait_for(&engine, id, 60, finished).await;
    }
}

#[tokio::test]
async fn redownload_finished_package() {
    let env = Env::new("redownload").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let size = 2 * MB;
    let p = add(&engine, format!("http://{addr}/file/{size}/again.bin")).await;
    wait_for(&engine, &p.id, 30, finished).await;
    let path = env.downloads().join("again").join("again.bin");
    std::fs::write(&path, b"corrupted").unwrap();

    // Reset without starting: files deleted, package waits paused.
    engine.redownload_package(&p.id, false).await.unwrap();
    let reset = engine.package(&p.id).await.unwrap();
    assert!(reset.finished_at.is_none());
    assert!(!path.exists(), "old files should be deleted");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let reset = engine.package(&p.id).await.unwrap();
    assert_eq!(reset.files[0].status, FileStatus::Paused);
    assert_eq!(reset.files[0].bytes_done, 0);

    engine.resume_package(&p.id).await.unwrap();
    wait_for(&engine, &p.id, 30, finished).await;
    assert_content(path.clone(), size);

    // Reset and start right away.
    std::fs::write(&path, b"corrupted").unwrap();
    engine.redownload_package(&p.id, true).await.unwrap();
    let p = wait_for(&engine, &p.id, 30, finished).await;
    assert_eq!(p.files[0].status, FileStatus::Done);
    assert_content(path, size);
}

#[tokio::test]
async fn download_folder_is_a_setting() {
    let env = Env::new("dldir").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let first = add(&engine, format!("http://{addr}/file/1000/one.bin")).await;
    let first = wait_for(&engine, &first.id, 30, finished).await;
    assert!(env.downloads().join("one").join("one.bin").is_file());

    // Refused while a download is partly done: its partial files live in the old folder.
    let slow = add(
        &engine,
        format!("http://{addr}/file/{}/slow.bin?rate=500000", 8 * MB),
    )
    .await;
    let mut rx = engine.bus().subscribe();
    wait_progress(&mut rx, 1).await;
    let elsewhere = env.dir.join("elsewhere");
    let moved = Settings {
        download_dir: Some(elsewhere.display().to_string()),
        ..engine.settings()
    };
    let err = engine.update_settings(moved.clone()).await.unwrap_err();
    assert!(err.to_string().contains("in progress"), "{err}");
    engine.remove_package(&slow.id, true).await.unwrap();

    let relative = Settings {
        download_dir: Some("relative".into()),
        ..engine.settings()
    };
    assert!(engine.update_settings(relative).await.is_err());

    engine.update_settings(moved).await.unwrap();
    let p = add(&engine, format!("http://{addr}/file/1000/two.bin")).await;
    wait_for(&engine, &p.id, 30, finished).await;
    assert!(elsewhere.join("two").join("two.bin").is_file());
    // The earlier package still knows where it is.
    let first = engine.package(&first.id).await.unwrap();
    assert_eq!(
        first.download_path.as_deref(),
        Some(env.downloads().join("one").to_str().unwrap())
    );
}

/// Whatever the database says about a package's folder (old bugs, hand edits), deleting or
/// redownloading it never takes the download folder, the library or anything above them.
#[tokio::test]
async fn deleting_never_escapes_the_package_folder() {
    let env = Env::new("escape").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let library = env.dir.join("library");
    std::fs::create_dir_all(library.join("Movie")).unwrap();
    std::fs::write(library.join("Movie/movie.mkv"), b"users").unwrap();
    let settings = Settings {
        movies_dir: Some(library.display().to_string()),
        ..engine.settings()
    };
    engine.update_settings(settings).await.unwrap();
    let keep = add(&engine, format!("http://{addr}/file/1000/keep.bin")).await;
    wait_for(&engine, &keep.id, 30, finished).await;
    let kept = env.downloads().join("keep/keep.bin");
    // Another package's unfinished download, next to the others.
    let other = env.downloads().join("other/x.part");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    std::fs::write(&other, b"partial").unwrap();

    let downloads = env.downloads().display().to_string();
    let lib = library.display().to_string();
    let cases = [
        ("", downloads.clone()),
        ("", format!("{downloads}/")),
        (".", format!("{downloads}/.")),
        ("..", format!("{downloads}/keep/..")),
        ("downloads", downloads.clone()),
        ("library", lib.clone()),
        ("Movie", format!("{lib}/Movie/..")),
        // A folder in the library named like the package: was deletable once.
        ("Movie", format!("{lib}/Movie")),
        ("..", format!("{downloads}/other/..")),
        ("../../", format!("{downloads}/../../")),
        ("_etc_passwd", format!("{lib}/../library")),
        ("x", "/".into()),
        ("x", String::new()),
    ];
    for (i, (dir_name, path)) in cases.iter().enumerate() {
        for redownload in [false, true] {
            let p = add(
                &engine,
                format!("http://{addr}/file/1000/c{i}{redownload}.bin"),
            )
            .await;
            wait_for(&engine, &p.id, 30, finished).await;
            sqlx::query("UPDATE packages SET dir_name = ?, download_path = ? WHERE id = ?")
                .bind(dir_name)
                .bind(path)
                .bind(&p.id)
                .execute(&env.db)
                .await
                .unwrap();
            if redownload {
                engine.redownload_package(&p.id, false).await.unwrap();
            }
            engine.remove_package(&p.id, true).await.unwrap();
            settle_deletes().await;
            let case = format!("dir_name {dir_name:?}, path {path:?}, redownload {redownload}");
            assert!(kept.is_file(), "{case}: another package's files");
            assert!(library.join("Movie/movie.mkv").is_file(), "{case}: library");
            assert!(other.is_file(), "{case}: unfinished package");
        }
    }

    // Unfinished: lives in `<downloads>/<dir_name>`, so an empty name would be all of it.
    let p = engine
        .add_links(Intake {
            urls: vec![format!("http://{addr}/file/1000/never.bin")],
            autostart: Some(false),
            ..Default::default()
        })
        .await
        .unwrap()
        .packages
        .remove(0);
    sqlx::query("UPDATE packages SET dir_name = '' WHERE id = ?")
        .bind(&p.id)
        .execute(&env.db)
        .await
        .unwrap();
    engine.remove_package(&p.id, true).await.unwrap();
    settle_deletes().await;
    assert!(other.is_file());
    assert!(kept.is_file());

    // Single links: hostile names, and a link in the package folder that leads into the library.
    for name in [
        "../../../library/Movie/movie.mkv",
        "..",
        "",
        "/etc/passwd",
        "evil",
    ] {
        let p = add(
            &engine,
            format!("http://{addr}/file/100000000/slow.bin?rate=100000"),
        )
        .await;
        wait_for(&engine, &p.id, 30, |p| {
            p.files[0].bytes_done > 0 || p.files[0].status == FileStatus::Downloading
        })
        .await;
        engine.pause_package(&p.id).await.unwrap();
        let dir = env.downloads().join(&p.dir_name);
        std::fs::create_dir_all(&dir).unwrap();
        let _ = std::os::unix::fs::symlink(library.join("Movie"), dir.join("evil"));
        let _ = std::os::unix::fs::symlink(library.join("Movie/movie.mkv"), dir.join("evil.part"));
        sqlx::query("UPDATE files SET name = ? WHERE package_id = ?")
            .bind(name)
            .bind(&p.id)
            .execute(&env.db)
            .await
            .unwrap();
        let f = &engine.package(&p.id).await.unwrap().files[0];
        let _ = engine.redownload_link(&f.id).await;
        engine.pause_link(&f.id).await.unwrap();
        engine.remove_link(&f.id).await.unwrap();
        settle_deletes().await;
        assert!(
            library.join("Movie/movie.mkv").is_file(),
            "link {name:?}: library"
        );
        assert!(kept.is_file(), "link {name:?}: another package's files");
        assert!(other.is_file(), "link {name:?}: unfinished package");
    }
}

/// Package folders are deleted in the background.
async fn settle_deletes() {
    tokio::time::sleep(Duration::from_millis(200)).await;
}

/// A background intake is announced, its packages arrive, then it ends with the rejected links;
/// it is in the snapshot only while it runs.
#[tokio::test]
async fn intake_runs_in_background_with_events() {
    let env = Env::new("intake-events").await;
    let engine = env.engine().await;
    let mut rx = engine.bus().subscribe();
    let started = engine
        .start_links(Intake {
            text: Some("http://127.0.0.1:1/file/10/a.bin".into()),
            autostart: Some(false),
            ..Default::default()
        })
        .unwrap();
    let id = started.id.clone();
    let (mut announced, mut packages) = (false, 0);
    let rejected = loop {
        let ev = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("intake did not finish")
            .unwrap();
        match ev {
            Event::Intake { intake } if intake.id == id => {
                assert_eq!(intake.links, 1);
                announced = true;
            }
            Event::Package { .. } => packages += 1,
            Event::IntakeDone {
                id: done,
                rejected,
                error,
            } if done == id => {
                assert!(error.is_none(), "{error:?}");
                break rejected;
            }
            _ => {}
        }
    };
    assert!(announced);
    assert!(packages >= 1, "the package arrives before intake_done");
    assert!(rejected.is_empty());
    assert_eq!(started.finish().await.unwrap().packages.len(), 1);
    let Event::Snapshot { intakes, .. } = engine.snapshot().await.unwrap() else {
        panic!("not a snapshot")
    };
    assert!(intakes.is_empty());
    assert!(
        engine.start_links(Intake::default()).is_err(),
        "no links: refused up front"
    );
}

#[tokio::test]
async fn single_link_actions() {
    let env = Env::new("links").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let mut rx = engine.bus().subscribe();
    let size = 16 * MB;
    let res = engine
        .add_links(Intake {
            urls: vec![
                format!("http://{addr}/file/{size}/movie.part1.rar?rate=2000000"),
                format!("http://{addr}/file/{size}/movie.part2.rar?rate=2000000"),
            ],
            autostart: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(res.packages.len(), 1, "{:?}", res.packages);
    let p = &res.packages[0];
    assert_eq!(p.files.len(), 2);
    let (a, b) = (p.files[0].id.clone(), p.files[1].id.clone());
    wait_progress(&mut rx, MB).await;

    // Pausing one link leaves the other running.
    engine.pause_link(&a).await.unwrap();
    let p = engine.package(&p.id).await.unwrap();
    let status = |p: &PackageView, id: &str| p.files.iter().find(|f| f.id == id).unwrap().status;
    assert_eq!(status(&p, &a), FileStatus::Paused);
    assert_ne!(status(&p, &b), FileStatus::Paused);

    // Redownload throws away what was there, and queues it.
    engine.redownload_link(&a).await.unwrap();
    let p = engine.package(&p.id).await.unwrap();
    let f = p.files.iter().find(|f| f.id == a).unwrap();
    assert_eq!(f.bytes_done, 0);
    assert!(
        !env.downloads()
            .join(&p.dir_name)
            .join(format!("{}.part", f.name))
            .exists()
    );
    engine.pause_link(&a).await.unwrap();
    engine.resume_link(&a).await.unwrap();
    assert_ne!(
        status(&engine.package(&p.id).await.unwrap(), &a),
        FileStatus::Paused
    );

    // Removing links; the last one takes the package with it.
    engine.remove_link(&b).await.unwrap();
    assert_eq!(engine.package(&p.id).await.unwrap().files.len(), 1);
    engine.remove_link(&a).await.unwrap();
    assert!(engine.package(&p.id).await.is_err());
    assert!(!env.downloads().join(&p.dir_name).exists());
}

/// Redownloading a link while it runs starts it over, and it finishes: the stopped transfer's
/// late "cancelled" must not be taken for the new one's.
#[tokio::test]
async fn redownload_running_link_restarts() {
    let env = Env::new("relink").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let mut rx = engine.bus().subscribe();
    let size = 3 * MB;
    let p = add(
        &engine,
        format!("http://{addr}/file/{size}/r.bin?rate=1500000"),
    )
    .await;
    wait_progress(&mut rx, MB / 2).await;

    let id = p.files[0].id.clone();
    engine.redownload_link(&id).await.unwrap();
    // Live progress again: the new transfer is tracked.
    wait_progress(&mut rx, 1).await;
    let p = wait_for(&engine, &p.id, 30, finished).await;
    assert_eq!(p.files[0].status, FileStatus::Done);
    assert_content(env.downloads().join(&p.dir_name).join("r.bin"), size);
}

/// The same for a whole package redownloaded while it runs.
#[tokio::test]
async fn redownload_running_package_restarts() {
    let env = Env::new("repkg").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let mut rx = engine.bus().subscribe();
    let size = 3 * MB;
    let p = add(
        &engine,
        format!("http://{addr}/file/{size}/r.bin?rate=1500000"),
    )
    .await;
    wait_progress(&mut rx, MB / 2).await;

    engine.redownload_package(&p.id, true).await.unwrap();
    wait_progress(&mut rx, 1).await;
    let p = wait_for(&engine, &p.id, 30, finished).await;
    assert_eq!(p.files[0].status, FileStatus::Done);
    assert_content(env.downloads().join(&p.dir_name).join("r.bin"), size);
}

/// Package folders sit next to the user's own: a folder that appears by the package's name
/// before the download starts is refused, never downloaded into or deleted.
#[tokio::test]
async fn users_folder_by_the_package_name_is_left_alone() {
    let env = Env::new("users-folder").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let p = engine
        .add_links(Intake {
            urls: vec![format!("http://{addr}/file/1000/x.bin")],
            autostart: Some(false),
            ..Default::default()
        })
        .await
        .unwrap()
        .packages
        .remove(0);
    let users = env.downloads().join(&p.dir_name).join("users.txt");
    std::fs::create_dir_all(users.parent().unwrap()).unwrap();
    std::fs::write(&users, b"users").unwrap();

    engine.confirm_package(&p.id, true).await.unwrap();
    wait_for(&engine, &p.id, 30, |p| {
        p.files[0].status == FileStatus::Failed
    })
    .await;
    engine.remove_package(&p.id, true).await.unwrap();
    settle_deletes().await;
    assert!(users.is_file());
}

/// A pause while the checksum runs keeps the finished `.part`: resuming checks it again instead
/// of downloading a second copy under another name, which no archive set would recognise.
#[tokio::test]
async fn pause_while_verifying_keeps_the_download() {
    let env = Env::new("pauseverify").await;
    let (addr, stats) = server::spawn().await;
    let engine = env.engine().await;
    let mut rx = engine.bus().subscribe();
    let size = 2 * MB;
    let intake = Intake {
        urls: vec![
            format!("http://{addr}/file/10/check.sfv"),
            format!("http://{addr}/file/{size}/a.part1.rar?rate={MB}"),
        ],
        name: Some("pkg".into()),
        autostart: Some(true),
        ..Default::default()
    };
    let p = engine.add_links(intake).await.unwrap().packages.remove(0);
    let status = |p: &PackageView, name: &str| {
        let f = p.files.iter().find(|f| f.name == name);
        f.map(|f| f.status)
    };
    wait_for(&engine, &p.id, 20, |p| {
        status(p, "check.sfv") == Some(FileStatus::Done)
    })
    .await;
    // Reading a pipe nobody writes to blocks: the check of the RAR part hangs on its SFV.
    let sfv = env.downloads().join("pkg/check.sfv");
    std::fs::remove_file(&sfv).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&sfv).status();
    assert!(made.unwrap().success());
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Event::Progress(p) = rx.recv().await.unwrap()
                && p.files.iter().any(|f| f.verifying)
            {
                return;
            }
        }
    })
    .await
    .expect("never verified");

    engine.pause_package(&p.id).await.unwrap();
    // Lets the hanging read end.
    std::fs::write(&sfv, "").unwrap();
    std::fs::remove_file(&sfv).unwrap();
    let served = stats.bytes_served.load(Ordering::Relaxed);
    engine.resume_package(&p.id).await.unwrap();
    let p = wait_for(&engine, &p.id, 20, finished).await;
    assert_eq!(status(&p, "a.part1.rar"), Some(FileStatus::Done));
    assert_content(env.downloads().join("pkg/a.part1.rar"), size);
    let again = stats.bytes_served.load(Ordering::Relaxed) - served;
    assert!(again < MB, "downloaded again: {again} bytes");
}

#[tokio::test]
async fn same_name_added_at_once_gets_two_folders() {
    let env = Env::new("samename").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let add = |n: u32| {
        engine.add_links(Intake {
            urls: vec![format!("http://{addr}/file/10/{n}.bin")],
            name: Some("Same".into()),
            autostart: Some(false),
            ..Default::default()
        })
    };
    let (a, b, c) = tokio::join!(add(1), add(2), add(3));
    let mut dirs: Vec<String> = [a, b, c]
        .into_iter()
        .map(|r| r.unwrap().packages.remove(0).dir_name)
        .collect();
    dirs.sort();
    assert_eq!(dirs, ["Same", "Same (2)", "Same (3)"]);
}

/// Stopped between the last file and finishing the package: the next start finishes it.
#[tokio::test]
async fn complete_package_is_finished_after_restart() {
    let env = Env::new("recover").await;
    let (addr, _) = server::spawn().await;
    let engine = env.engine().await;
    let p = add(&engine, format!("http://{addr}/file/10/a.bin")).await;
    wait_for(&engine, &p.id, 20, finished).await;
    engine.shutdown().await;
    sqlx::query("UPDATE packages SET finished_at = NULL, download_path = NULL")
        .execute(&env.db)
        .await
        .unwrap();
    let engine = env.engine().await;
    wait_for(&engine, &p.id, 20, finished).await;
}
