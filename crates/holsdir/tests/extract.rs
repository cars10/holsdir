//! End to end: download real archives, find the password, extract (also nested archives),
//! clean up, run hooks. Needs 7-Zip (`7zz` or `7z`) in PATH.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use holsdir::Settings;
use holsdir::db::vault::Vault;
use holsdir::engine::extract::sevenzip::SevenZip;
use holsdir::engine::{Engine, EngineConfig, Intake};
use holsdir::events::Bus;
use holsdir::model::{ArchiveStatus, PackageView};
use holsdir::settings::Hook;

struct Env {
    dir: PathBuf,
    engine: Engine,
    base: String,
}

impl Env {
    async fn new(name: &str) -> Self {
        Self::with(name, |_| {}).await
    }

    async fn with(name: &str, adjust: impl FnOnce(&mut EngineConfig)) -> Self {
        let tool = SevenZip::find().expect("these tests need 7-Zip (7zz or 7z) in PATH");
        let dir =
            std::env::temp_dir().join(format!("holsdir-extract-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("serve")).unwrap();

        // Plain file server for the archives.
        let serve = dir.join("serve");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().route(
            "/f/{name}",
            axum::routing::get(
                move |axum::extract::Path(name): axum::extract::Path<String>,
                      axum::extract::RawQuery(q): axum::extract::RawQuery| {
                    let path = serve.join(&name);
                    async move {
                        // `?slow`: hold the download back, as if the file were still coming.
                        if q.as_deref() == Some("slow") {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                        match std::fs::read(path) {
                            Ok(b) => Ok((
                                [(
                                    "content-disposition",
                                    format!("attachment; filename=\"{name}\""),
                                )],
                                b,
                            )),
                            Err(_) => Err(axum::http::StatusCode::NOT_FOUND),
                        }
                    }
                },
            ),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let db = holsdir::db::connect(&dir.join("data")).await.unwrap();
        let mut cfg = EngineConfig::new(dir.join("downloads"), Vault::from_key(&[4; 32]));
        cfg.sevenzip = Some(tool);
        // No real metadata lookups from tests.
        cfg.tvmaze_url = "http://127.0.0.1:9".into();
        cfg.tmdb_url = "http://127.0.0.1:9".into();
        adjust(&mut cfg);
        let engine = Engine::start(db, Bus::new(), cfg).await.unwrap();
        let hook_log = dir.join("hooks.log");
        let settings = Settings {
            hooks: vec![Hook {
                event: "*".into(),
                command: format!(
                    "echo \"$HOLSDIR_EVENT $HOLSDIR_PACKAGE_NAME\" >> '{}'",
                    hook_log.display()
                ),
                enabled: true,
            }],
            ..engine.settings()
        };
        engine.update_settings(settings).await.unwrap();
        Self { dir, engine, base }
    }

    fn sevenzip(&self, args: &[&str]) {
        let tool = SevenZip::find().unwrap().path;
        let out = Command::new(tool)
            .args(args)
            .current_dir(self.dir.join("src"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "7z {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn write_src(&self, name: &str, data: &[u8]) {
        std::fs::write(self.dir.join("src").join(name), data).unwrap();
    }

    /// Moves built archives into the served directory and returns their URLs.
    fn publish(&self, names: &[&str]) -> Vec<String> {
        names
            .iter()
            .map(|n| {
                std::fs::rename(self.dir.join("src").join(n), self.dir.join("serve").join(n))
                    .unwrap();
                format!("{}/f/{n}", self.base)
            })
            .collect()
    }

    async fn add(&self, urls: Vec<String>, name: &str) -> PackageView {
        let intake = Intake {
            urls,
            name: Some(name.into()),
            autostart: Some(true),
            ..Default::default()
        };
        self.engine
            .add_links(intake)
            .await
            .unwrap()
            .packages
            .remove(0)
    }

    async fn wait(&self, id: &str, what: &str, done: impl Fn(&PackageView) -> bool) -> PackageView {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let p = self.engine.package(id).await.unwrap();
            if done(&p) {
                return p;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: files {:?} archives {:?}",
                p.files,
                p.archives
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn hook_events(&self) -> String {
        std::fs::read_to_string(self.dir.join("hooks.log")).unwrap_or_default()
    }

    fn served(&self, name: &str) -> PathBuf {
        self.dir.join("downloads").join(name)
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Finished, or held back (unfinished) by a failed extraction.
fn settled(p: &PackageView) -> bool {
    let failed = p.archives.iter().any(|a| {
        matches!(
            a.status,
            ArchiveStatus::Failed | ArchiveStatus::NeedsPassword
        )
    });
    (p.finished_at.is_some() || failed) && p.archives.iter().all(|a| !a.status.is_active())
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|r| {
            r.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[tokio::test]
async fn multivolume_password_nested_cleanup_and_hooks() {
    let env = Env::new("full").await;
    let movie: Vec<u8> = (0..3_000_000u32).map(|i| (i * 31 % 251) as u8).collect();
    env.write_src("movie.bin", &movie);
    env.write_src("inner.txt", b"nested content");
    env.sevenzip(&["a", "nested.zip", "inner.txt"]);
    // Encrypted headers, 1 MB volumes: Show.7z.001 .. Show.7z.003
    env.sevenzip(&[
        "a",
        "-v1m",
        "-psecret",
        "-mhe=on",
        "-mx=0",
        "Show.7z",
        "movie.bin",
        "nested.zip",
    ]);
    let urls = env.publish(&["Show.7z.001", "Show.7z.002", "Show.7z.003"]);
    env.engine
        .set_passwords(vec!["wrong".into(), "secret".into()])
        .await
        .unwrap();

    let p = env.add(urls, "Show").await;
    let p = env
        .wait(&p.id, "extraction", |p| settled(p) && p.archives.len() == 2)
        .await;
    assert!(
        p.archives.iter().all(|a| a.status == ArchiveStatus::Done),
        "{:?}",
        p.archives
    );
    assert_eq!(
        p.archives[1].depth, 1,
        "nested.zip is a second-level archive"
    );

    let dir = env.served("Show");
    assert_eq!(std::fs::read(dir.join("movie.bin")).unwrap(), movie);
    assert_eq!(
        std::fs::read_to_string(dir.join("inner.txt")).unwrap(),
        "nested content"
    );
    assert_eq!(
        files_in(&dir),
        [".holsdir", "inner.txt", "movie.bin"],
        "archives are deleted after extraction"
    );
    assert_eq!(
        env.engine.passwords().await.unwrap()[0],
        "secret",
        "successful password moves up"
    );

    // Hooks run in the background; give them a moment.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let events = env.hook_events();
    for e in [
        "links_added",
        "package_queued",
        "download_started",
        "file_done",
        "download_done",
        "extraction_done",
        "package_finished",
    ] {
        assert!(
            events.contains(&format!("{e} Show")),
            "hook {e} missing in:\n{events}"
        );
    }
    let filter = holsdir::db::log::Filter {
        package_id: Some(p.id.clone()),
        limit: 50,
        ..Default::default()
    };
    let log = env.engine.log(&filter).await.unwrap();
    assert!(
        log.iter()
            .any(|l| l.message.starts_with("extracted Show.7z.001")),
        "{log:?}"
    );
}

#[tokio::test]
async fn archive_bombs_are_stopped() {
    let allow = |n: u64| move |cfg: &mut EngineConfig| cfg.extract_always_allowed = n;
    let env = Env::with("bomb", allow(64 << 20)).await;
    // Says how big it is: refused up front.
    env.write_src("zeros.bin", &vec![0; 100 << 20]);
    env.sevenzip(&["a", "honest.7z", "zeros.bin"]);
    // Small enough outside, too big with the archive inside.
    env.write_src("half.bin", &vec![0; 40 << 20]);
    env.sevenzip(&["a", "inner.7z", "half.bin"]);
    env.sevenzip(&["a", "nested.7z", "inner.7z", "half.bin"]);
    // bzip2 doesn't say: 7-Zip is stopped while it writes. 3 GB of zeros.
    let src = env.dir.join("src");
    std::fs::File::create(src.join("liar.tar"))
        .and_then(|f| f.set_len(3 << 30))
        .unwrap();
    env.sevenzip(&["a", "-mx1", "liar.tar.bz2", "liar.tar"]);

    for (archive, left) in [
        ("honest.7z", vec![".holsdir", "honest.7z"]),
        ("nested.7z", vec![".holsdir", "half.bin", "inner.7z"]),
        ("liar.tar.bz2", vec![".holsdir", "liar.tar.bz2"]),
    ] {
        let p = env.add(env.publish(&[archive]), archive).await;
        let p = env.wait(&p.id, archive, settled).await;
        let failed = p.archives.last().unwrap();
        assert_eq!(failed.status, ArchiveStatus::Failed, "{archive}");
        let error = failed.error.as_deref().unwrap();
        assert!(error.contains("archive bomb"), "{archive}: {error}");
        assert_eq!(
            files_in(&env.served(archive)),
            left,
            "what it wrote is gone"
        );
    }
}

#[tokio::test]
async fn keeps_the_configured_space_free() {
    let env = Env::new("minfree").await;
    let set = async |extract_min_free| {
        let settings = Settings {
            extract_min_free,
            ..env.engine.settings()
        };
        env.engine.update_settings(settings).await.unwrap();
    };
    set(1 << 60).await;
    env.write_src("doc.txt", b"hello");
    env.sevenzip(&["a", "doc.7z", "doc.txt"]);
    let p = env.add(env.publish(&["doc.7z"]), "Doc").await;
    let p = env.wait(&p.id, "refused", settled).await;
    let error = p.archives[0].error.as_deref().unwrap();
    assert!(error.contains("not enough disk space"), "{error}");

    set(0).await;
    env.engine.retry_extraction(&p.id, None).await.unwrap();
    env.wait(&p.id, "retry", |p| p.finished_at.is_some()).await;
    assert_eq!(files_in(&env.served("Doc")), [".holsdir", "doc.txt"]);
}

#[tokio::test]
async fn compressed_tar_is_unpacked_fully() {
    let env = Env::new("tarxz").await;
    env.write_src("doc.txt", b"hello");
    env.sevenzip(&["a", "docs.tar", "doc.txt"]);
    env.sevenzip(&["a", "docs.tar.xz", "docs.tar"]);
    let p = env.add(env.publish(&["docs.tar.xz"]), "Docs").await;
    env.wait(&p.id, "both layers", |p| p.finished_at.is_some())
        .await;
    assert_eq!(files_in(&env.served("Docs")), [".holsdir", "doc.txt"]);
}

#[tokio::test]
async fn unknown_password_then_retry() {
    let env = Env::new("password").await;
    env.write_src("doc.txt", b"secret doc");
    env.sevenzip(&["a", "-ptopsecret", "locked.7z", "doc.txt"]);
    let urls = env.publish(&["locked.7z"]);

    let p = env.add(urls, "Locked").await;
    let p = env.wait(&p.id, "needs password", settled).await;
    assert_eq!(p.archives[0].status, ArchiveStatus::NeedsPassword);
    assert!(
        p.finished_at.is_none(),
        "a failed extraction holds the package back"
    );
    assert!(
        env.served("Locked/locked.7z").exists(),
        "files stay in the package folder"
    );

    env.engine
        .retry_extraction(&p.id, Some("topsecret"))
        .await
        .unwrap();
    env.wait(&p.id, "retry", |p| {
        p.archives[0].status == ArchiveStatus::Done && p.finished_at.is_some()
    })
    .await;
    assert_eq!(
        env.engine.passwords().await.unwrap(),
        ["topsecret"],
        "a password that worked is saved"
    );
    let dir = env.served("Locked");
    assert_eq!(
        std::fs::read_to_string(dir.join("doc.txt")).unwrap(),
        "secret doc"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    let events = env.hook_events();
    assert!(
        events.contains("package_failed Locked") && events.contains("package_finished Locked"),
        "{events}"
    );
}

#[tokio::test]
async fn refuses_path_traversal() {
    let env = Env::new("traversal").await;
    // 7-Zip itself refuses to create such entries; Python's zipfile doesn't.
    let script = "import zipfile,sys; z=zipfile.ZipFile(sys.argv[1],'w'); z.writestr('../evil.txt','x'); z.writestr('ok.txt','y'); z.close()";
    let built = Command::new("python3")
        .args(["-c", script])
        .arg(env.dir.join("src/evil.zip"))
        .status();
    assert!(built.is_ok_and(|s| s.success()), "needs python3");
    let urls = env.publish(&["evil.zip"]);
    let p = env.add(urls, "Evil").await;
    let p = env.wait(&p.id, "refusal", settled).await;
    assert_eq!(p.archives[0].status, ArchiveStatus::Failed);
    assert!(
        p.archives[0]
            .error
            .as_deref()
            .unwrap()
            .contains("unsafe path")
    );
    assert!(!env.dir.join("downloads/evil.txt").exists());
    assert!(
        !env.served("Evil/ok.txt").exists(),
        "nothing is extracted from a refused archive"
    );

    // Given up on: finishing moves it out as it is.
    env.engine.finish_package(&p.id).await.unwrap();
    let p = env.engine.package(&p.id).await.unwrap();
    assert!(p.finished_at.is_some());
    assert!(env.served("Evil").join("evil.zip").exists());
}

#[tokio::test]
async fn missing_part_holds_the_package_back() {
    let env = Env::new("missing").await;
    let data: Vec<u8> = (0..2_500_000u32).map(|i| (i % 253) as u8).collect();
    env.write_src("big.bin", &data);
    env.sevenzip(&["a", "-v1m", "-mx=0", "Set.7z", "big.bin"]);
    let mut urls = env.publish(&["Set.7z.001", "Set.7z.003"]);
    urls.insert(1, format!("{}/f/Set.7z.002", env.base)); // never published: 404

    let p = env.add(urls, "Set").await;
    let p = env
        .wait(&p.id, "dead part", |p| {
            p.files.iter().all(|f| f.status.is_finished())
        })
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let now = env.engine.package(&p.id).await.unwrap();
    assert!(now.finished_at.is_none() && now.archives.is_empty());
    let events = env.hook_events();
    assert_eq!(events.matches("package_failed").count(), 1, "{events}");

    // It's back: only that part downloads, and the set extracts by itself.
    env.publish(&["Set.7z.002"]);
    env.engine.recheck_links(&p.id).await.unwrap();
    env.wait(&p.id, "extraction", |p| p.finished_at.is_some())
        .await;
    assert_eq!(
        std::fs::read(env.served("Set").join("big.bin")).unwrap(),
        data
    );
}

/// While a link is offline its name may be unknown, so the set is tried without it. It is tried
/// again, as a whole, once the part is there; also when that is the first one.
#[tokio::test]
async fn a_part_without_a_name_joins_its_set_later() {
    for late in ["Set.part1.rar", "Set.part2.rar"] {
        let env = Env::new(&format!("nameless-{late}")).await;
        let mut urls = Vec::new();
        for n in 1..=3 {
            let fixture = format!(
                "{}/tests/fixtures/rar5/comp.part{n}.rar",
                env!("CARGO_MANIFEST_DIR")
            );
            env.write_src(
                &format!("Set.part{n}.rar"),
                &std::fs::read(fixture).unwrap(),
            );
            urls.extend(env.publish(&[&format!("Set.part{n}.rar")]));
        }
        let hidden = env.dir.join("hidden.rar");
        std::fs::rename(env.dir.join("serve").join(late), &hidden).unwrap();
        // As from a hoster whose links don't say the name.
        let nameless = |u: &String| u.ends_with(late);
        let i = urls.iter().position(nameless).unwrap();
        urls[i] = format!("{}/f/x1y2z3", env.base);

        let p = env.add(urls, "Set").await;
        let p = env.wait(&p.id, "failed without it", settled).await;
        assert_eq!(p.archives[0].status, ArchiveStatus::Failed);

        std::fs::rename(&hidden, env.dir.join("serve").join(late)).unwrap();
        let link = p
            .files
            .iter()
            .find(|f| f.status != holsdir::model::FileStatus::Done);
        let url = format!("{}/f/{late}", env.base);
        env.engine
            .replace_link(&link.unwrap().id, &url)
            .await
            .unwrap();
        let p = env
            .wait(&p.id, "extracted", |p| p.finished_at.is_some())
            .await;
        assert_eq!(p.archives.len(), 1, "{:?}", p.archives);
        assert!(env.served("Set/movie.mkv").is_file());
        assert!(!env.served("Set").join(late).exists(), "cleaned up too");
    }
}

/// The extraction folder may be a library folder: a folder of the user's that is named like
/// the package is neither extracted into nor organized from nor deleted.
#[tokio::test]
async fn never_extracts_into_a_users_folder() {
    let env = Env::new("usersdir").await;
    let out = env.dir.join("library");
    std::fs::create_dir_all(out.join("Show")).unwrap();
    std::fs::write(out.join("Show/episode.mkv"), b"users").unwrap();
    let settings = Settings {
        extract_dir: Some(out.display().to_string()),
        ..env.engine.settings()
    };
    env.engine.update_settings(settings).await.unwrap();

    env.write_src("movie.bin", b"movie");
    env.sevenzip(&["a", "Show.7z", "movie.bin"]);
    let urls = env.publish(&["Show.7z"]);
    let p = env.add(urls, "Show").await;
    assert_eq!(p.dir_name, "Show (2)");
    let p = env.wait(&p.id, "extraction", settled).await;
    assert_eq!(
        p.archives[0].status,
        ArchiveStatus::Done,
        "{:?}",
        p.archives
    );
    assert_eq!(files_in(&out.join("Show")), ["episode.mkv"]);
    assert_eq!(files_in(&out.join("Show (2)")), [".holsdir", "movie.bin"]);
}

#[tokio::test]
async fn extracts_to_separate_dir() {
    let env = Env::new("outdir").await;
    let out = env.dir.join("extracted");
    let settings = Settings {
        extract_dir: Some(out.display().to_string()),
        ..env.engine.settings()
    };
    env.engine.update_settings(settings).await.unwrap();

    env.write_src("inner.txt", b"nested content");
    env.sevenzip(&["a", "nested.zip", "inner.txt"]);
    env.write_src("movie.bin", b"movie");
    env.sevenzip(&["a", "Show.7z", "movie.bin", "nested.zip"]);
    let urls = env.publish(&["Show.7z"]);

    let p = env.add(urls, "Show").await;
    let p = env
        .wait(&p.id, "extraction", |p| settled(p) && p.archives.len() == 2)
        .await;
    assert!(
        p.archives.iter().all(|a| a.status == ArchiveStatus::Done),
        "{:?}",
        p.archives
    );
    let top = p.archives.iter().find(|a| a.depth == 0).unwrap();
    assert_eq!(
        top.extracted_to.as_deref(),
        Some(out.join("Show").to_str().unwrap())
    );
    assert_eq!(top.extracted_files, Some(2));
    assert!(top.extracted_bytes.unwrap() > 0);
    assert_eq!(
        files_in(&out.join("Show")),
        [".holsdir", "inner.txt", "movie.bin"],
        "both levels land in the extract dir (marked as ours), nested archive cleaned up there"
    );
    // Not organizing: the emptied download folder goes too.
    env.wait(&p.id, "download folder removal", |p| p.folder_removed)
        .await;
    assert!(!env.served("Show").exists());

    let mut bad = env.engine.settings();
    bad.extract_dir = Some("relative/path".into());
    assert!(env.engine.update_settings(bad).await.is_err());

    // Below a file: unusable even for root, which ignores permission bits.
    let file = out.join("Show").join("inner.txt");
    let mut unwritable = env.engine.settings();
    unwritable.extract_dir = Some(file.join("sub").display().to_string());
    let err = env
        .engine
        .update_settings(unwritable.clone())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not writable"), "{err}");
    // Not checked while extraction is off, but again when it is switched on.
    unwritable.extract = false;
    env.engine
        .update_settings(unwritable.clone())
        .await
        .unwrap();
    unwritable.extract = true;
    assert!(env.engine.update_settings(unwritable).await.is_err());
}

#[tokio::test]
async fn per_package_extract_override() {
    let env = Env::new("override").await;
    env.write_src("a.txt", b"a");
    env.sevenzip(&["a", "Off.7z", "a.txt"]);
    env.write_src("b.txt", b"b");
    env.sevenzip(&["a", "On.7z", "b.txt"]);
    let urls = env.publish(&["Off.7z", "On.7z"]);

    let add = |url: &String, name: &str, extract| Intake {
        urls: vec![url.clone()],
        name: Some(name.into()),
        autostart: Some(true),
        extract,
        ..Default::default()
    };
    let off = env
        .engine
        .add_links(add(&urls[0], "Off", Some(false)))
        .await
        .unwrap();
    let on = env
        .engine
        .add_links(add(&urls[1], "On", None))
        .await
        .unwrap();

    let on = env.wait(&on.packages[0].id, "extraction", settled).await;
    assert_eq!(on.archives.len(), 1);
    assert_eq!(files_in(&env.served("On")), [".holsdir", "b.txt"]);

    let off = env
        .wait(&off.packages[0].id, "finish", |p| p.finished_at.is_some())
        .await;
    assert!(
        off.archives.is_empty(),
        "extraction switched off for this package"
    );
    assert_eq!(off.extract, Some(false));
    assert_eq!(files_in(&env.served("Off")), [".holsdir", "Off.7z"]);

    // Extract now, although extraction is off for the package.
    env.engine.retry_extraction(&off.id, None).await.unwrap();
    let off = env
        .wait(&off.id, "extract now", |p| {
            p.archives.len() == 1 && settled(p)
        })
        .await;
    assert_eq!(off.archives[0].status, ArchiveStatus::Done);
    assert_eq!(files_in(&env.served("Off")), [".holsdir", "a.txt"]);
    let again = env
        .engine
        .retry_extraction(&off.id, None)
        .await
        .unwrap_err();
    assert!(again.to_string().contains("nothing to extract"), "{again}");
}

#[tokio::test]
async fn each_archive_is_organized_while_the_rest_downloads() {
    let env = Env::new("early").await;
    let media = env.dir.join("media");
    let settings = Settings {
        organize: true,
        movies_dir: Some(media.join("Movies").display().to_string()),
        // The defaults live under /holsdir/media, which only exists in the image, not on CI.
        series_dir: Some(media.join("Series").display().to_string()),
        unsorted_dir: Some(media.join("Unsorted").display().to_string()),
        // A fixed, readable path; the defaults are covered by organize::tests.
        movie_template: "{title} ({year})/{title} ({year})".into(),
        ..env.engine.settings()
    };
    env.engine.update_settings(settings).await.unwrap();

    env.write_src("Alpha.2001.720p.mkv", b"alpha");
    env.sevenzip(&["a", "Alpha.2001.720p.7z", "Alpha.2001.720p.mkv"]);
    env.write_src("Beta.2002.720p.mkv", b"beta");
    env.sevenzip(&["a", "Beta.2002.720p.7z", "Beta.2002.720p.mkv"]);
    let urls = env.publish(&["Alpha.2001.720p.7z", "Beta.2002.720p.7z"]);
    let urls = vec![urls[0].clone(), format!("{}?slow", urls[1])];

    let p = env.add(urls, "Movies").await;
    let alpha = media.join("Movies/Alpha (2001)/Alpha (2001).mkv");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !alpha.is_file() {
        assert!(
            Instant::now() < deadline,
            "first archive not organized early"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let now = env.engine.package(&p.id).await.unwrap();
    assert!(
        now.finished_at.is_none(),
        "organized before the package finished"
    );
    assert_eq!(now.moves.len(), 1);

    let p = env
        .wait(&p.id, "organize", |p| {
            matches!(
                p.organize_status,
                Some(holsdir::model::OrganizeStatus::Done)
            )
        })
        .await;
    assert!(media.join("Movies/Beta (2002)/Beta (2002).mkv").is_file());
    assert_eq!(p.moves.len(), 2);
    assert_eq!(
        p.organize_note
            .as_deref()
            .map(|n| n.starts_with("2 file(s)")),
        Some(true)
    );
    assert!(p.folder_removed);
    assert!(!env.served("Movies").exists());
}

fn crc32(data: &[u8]) -> u32 {
    crc32fast::hash(data)
}

fn file<'a>(p: &'a PackageView, name: &str) -> &'a holsdir::model::FileView {
    p.files.iter().find(|f| f.name == name).unwrap()
}

/// The SFV downloads first; a file that doesn't match it is thrown away and fetched again.
#[tokio::test]
async fn sfv_mismatch_downloads_again() {
    let env = Env::new("sfv").await;
    let settings = Settings {
        max_parallel_downloads: 1,
        ..env.engine.settings()
    };
    env.engine.update_settings(settings).await.unwrap();
    env.write_src("good.bin", b"good data");
    env.write_src("bad.bin", b"arrived broken");
    let sfv = format!(
        "; test\r\ngood.bin {:08x}\r\nbad.bin {:08X}\r\n",
        crc32(b"good data"),
        crc32(b"what was uploaded")
    );
    env.write_src("check.sfv", sfv.as_bytes());
    let urls = env.publish(&["good.bin", "bad.bin", "check.sfv"]);

    let p = env.add(urls, "Sfv").await;
    let p = env
        .wait(&p.id, "mismatch", |p| {
            file(p, "bad.bin")
                .error
                .as_deref()
                .is_some_and(|e| e.contains("CRC mismatch"))
        })
        .await;
    let bad = file(&p, "bad.bin");
    assert_eq!(bad.status, holsdir::model::FileStatus::Waiting);
    assert_eq!(bad.bytes_done, 0);
    assert!(!env.served("Sfv/bad.bin").exists());
    let p = env
        .wait(&p.id, "good file", |p| {
            file(p, "good.bin").status == holsdir::model::FileStatus::Done
        })
        .await;
    assert!(p.finished_at.is_none());
}

/// An SFV that arrives last still checks what came before it.
#[tokio::test]
async fn late_sfv_checks_earlier_files() {
    let env = Env::new("latesfv").await;
    env.write_src("bad.bin", b"arrived broken");
    env.write_src(
        "late.sfv",
        format!("bad.bin {:08X}\n", crc32(b"x")).as_bytes(),
    );
    let mut urls = env.publish(&["bad.bin", "late.sfv"]);
    urls[1].push_str("?slow");

    let p = env.add(urls, "Late").await;
    env.wait(&p.id, "late check", |p| {
        file(p, "bad.bin")
            .error
            .as_deref()
            .is_some_and(|e| e.contains("CRC mismatch"))
    })
    .await;
    let p = env.engine.package(&p.id).await.unwrap();
    assert!(p.finished_at.is_none());
}

/// Checks pass but extraction fails: the package waits unfinished, the broken part is
/// downloaded again, and extraction runs again.
#[tokio::test]
async fn broken_part_redownloaded_after_failed_extraction() {
    let env = Env::new("brokenpart").await;
    let data: Vec<u8> = (0..2_500_000u32).map(|i| (i * 7 % 251) as u8).collect();
    env.write_src("big.bin", &data);
    env.sevenzip(&["a", "-v1m", "-mx=0", "Set.7z", "big.bin"]);
    let good = std::fs::read(env.dir.join("src/Set.7z.002")).unwrap();
    let mut broken = good.clone();
    broken[1000] ^= 0xff;
    std::fs::write(env.dir.join("src/Set.7z.002"), &broken).unwrap();
    let urls = env.publish(&["Set.7z.001", "Set.7z.002", "Set.7z.003"]);

    let p = env.add(urls, "Broken").await;
    let p = env.wait(&p.id, "failed extraction", settled).await;
    assert_eq!(
        p.archives[0].status,
        ArchiveStatus::Failed,
        "{:?}",
        p.archives
    );
    assert!(p.finished_at.is_none());
    assert!(
        !env.served("Broken/big.bin").exists(),
        "a failed run leaves no half-written files"
    );

    // The hoster has a good copy now.
    std::fs::write(env.dir.join("serve/Set.7z.002"), &good).unwrap();
    env.engine
        .redownload_link(&file(&p, "Set.7z.002").id)
        .await
        .unwrap();
    let p = env
        .wait(&p.id, "extracted and finished", |p| {
            p.finished_at.is_some()
                && p.archives.len() == 1
                && p.archives[0].status == ArchiveStatus::Done
        })
        .await;
    let out = std::path::PathBuf::from(p.download_path.unwrap()).join("big.bin");
    assert_eq!(std::fs::read(out).unwrap(), data);
}

/// A RAR part is checked against the checksums it carries as soon as it's downloaded: a broken
/// one is fetched again before the set is complete.
#[tokio::test]
async fn broken_rar_part_is_caught_on_download() {
    let env = Env::new("rarpart").await;
    let fixture = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rar5-volume.part1.rar"
    ))
    .unwrap();
    let mut broken = fixture.clone();
    broken[744 + 159 + 500] ^= 0x01; // packed data of the file continuing in part 2
    env.write_src("Good.part1.rar", &fixture);
    env.write_src("Bad.part1.rar", &broken);
    let urls = env.publish(&["Good.part1.rar", "Bad.part1.rar"]);

    let p = env.add(urls, "Parts").await;
    let p = env
        .wait(&p.id, "check", |p| {
            file(p, "Bad.part1.rar")
                .error
                .as_deref()
                .is_some_and(|e| e.contains("broken RAR part"))
                && file(p, "Good.part1.rar").status == holsdir::model::FileStatus::Done
        })
        .await;
    let bad = file(&p, "Bad.part1.rar");
    assert_eq!(bad.status, holsdir::model::FileStatus::Waiting);
    assert_eq!(bad.bytes_done, 0);
    assert!(!env.served("Parts/Bad.part1.rar").exists());
}

/// Real RAR volumes (see `engine::extract::volume` for how they were made): downloaded,
/// checked, extracted by 7-Zip; a part broken on the way is caught and fetched again before
/// anything is extracted.
async fn download_check_extract(env_name: &str, format: &str, parts: &[&str], broken: &str) {
    let env = Env::new(env_name).await;
    let dir = format!("{}/tests/fixtures/{format}", env!("CARGO_MANIFEST_DIR"));
    for name in parts {
        std::fs::copy(format!("{dir}/{name}"), env.dir.join("src").join(name)).unwrap();
    }
    // It arrives broken first; the hoster has the good one once it's asked again. The byte is
    // well inside the packed data that continues in the next part.
    let good = std::fs::read(env.dir.join("src").join(broken)).unwrap();
    let mut bad = good.clone();
    bad[good.len() / 3] ^= 0x20;
    std::fs::write(env.dir.join("src").join(broken), &bad).unwrap();
    let urls = env.publish(parts);

    let p = env.add(urls, "Set").await;
    env.wait(&p.id, "broken part caught", |p| {
        file(p, broken)
            .error
            .as_deref()
            .is_some_and(|e| e.contains("broken RAR part"))
    })
    .await;
    assert!(
        env.engine.package(&p.id).await.unwrap().archives.is_empty(),
        "no extraction with a broken part"
    );
    std::fs::write(env.dir.join("serve").join(broken), &good).unwrap();
    // Instead of waiting out the backoff.
    let id = file(&env.engine.package(&p.id).await.unwrap(), broken)
        .id
        .clone();
    env.engine.redownload_link(&id).await.unwrap();

    let p = env.wait(&p.id, "extraction", settled).await;
    assert_eq!(p.archives.len(), 1, "{:?}", p.archives);
    assert_eq!(
        p.archives[0].status,
        ArchiveStatus::Done,
        "{:?}",
        p.archives
    );
    let out = std::path::PathBuf::from(p.download_path.unwrap());
    let sha = |n: &str| {
        use sha2::Digest;
        hex::encode(sha2::Sha256::digest(std::fs::read(out.join(n)).unwrap()))
    };
    assert_eq!(
        sha("movie.mkv"),
        "3ba3301ad7d5a00023d4d6ec9a2f7d39613506d8922804d2cae937d988f9a83c"
    );
    assert_eq!(
        sha("notes.txt"),
        "246909a9753e517b2846ef65f320168f7fbf86e2cd414d70301b46c11d528b6b"
    );
    // Cleanup took the parts (the default): only what was extracted is left.
    let mut left = files_in(&out);
    left.retain(|n| !n.starts_with('.'));
    assert_eq!(left, ["movie.mkv", "notes.txt"]);
}

#[tokio::test]
async fn real_rar5_volumes() {
    let parts = ["comp.part1.rar", "comp.part2.rar", "comp.part3.rar"];
    download_check_extract("rar5", "rar5", &parts, "comp.part2.rar").await;
}

#[tokio::test]
async fn real_rar4_volumes_old_names() {
    let parts = ["old.rar", "old.r00", "old.r01", "old.r02"];
    download_check_extract("rar4", "rar4", &parts, "old.r00").await;
}

/// Removing a package while it extracts stops 7-Zip first. Left running, it went on into the
/// deleted folder, failed there, and reported `extraction_failed` for a package that was gone.
#[tokio::test]
async fn removing_stops_a_running_extraction() {
    let env = Env::new("cancelx").await;
    // Big enough that extracting takes a moment.
    let names: Vec<String> = (0..40).map(|i| format!("f{i:02}.bin")).collect();
    for (i, n) in names.iter().enumerate() {
        let data: Vec<u8> = (0..8_000_000u32)
            .map(|x| (x.wrapping_mul(i as u32 + 7) % 251) as u8)
            .collect();
        env.write_src(n, &data);
    }
    let mut args = vec!["a", "-mx=1", "Big.7z"];
    args.extend(names.iter().map(String::as_str));
    env.sevenzip(&args);
    let urls = env.publish(&["Big.7z"]);

    let p = env.add(urls, "Big").await;
    env.wait(&p.id, "extracting", |p| {
        p.archives
            .iter()
            .any(|a| a.status == ArchiveStatus::Extracting)
    })
    .await;
    env.engine.remove_package(&p.id, true).await.unwrap();

    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!env.served("Big").exists());
    let events = env.hook_events();
    assert!(!events.contains("extraction_"), "{events}");
}
