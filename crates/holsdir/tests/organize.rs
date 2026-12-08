//! End to end: download, then organize into the media library with names from a fake TVmaze.

mod support;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::Query;
use axum::routing::get;
use holsdir::Settings;
use holsdir::db::vault::Vault;
use holsdir::engine::{Engine, EngineConfig, Intake};
use holsdir::events::Bus;
use holsdir::model::{OrganizeStatus, PackageView};
use serde_json::{Value, json};
use support::server;

struct Env {
    dir: PathBuf,
    engine: Engine,
    files: SocketAddr,
}

impl Env {
    async fn new(name: &str, language: Option<&str>) -> Self {
        Self::with_tmdb(name, language, None).await
    }

    async fn with_tmdb(name: &str, language: Option<&str>, tmdb_key: Option<&str>) -> Self {
        Self::build(name, language, tmdb_key, false).await
    }

    /// Against the real TMDB and TVmaze.
    async fn live(name: &str, tmdb_key: Option<&str>) -> Self {
        Self::build(name, None, tmdb_key, true).await
    }

    async fn build(name: &str, language: Option<&str>, tmdb_key: Option<&str>, live: bool) -> Self {
        let dir =
            std::env::temp_dir().join(format!("holsdir-organize-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (files, _) = server::spawn().await;

        let tvmaze = axum::Router::new()
            .route(
                "/search/shows",
                get(|Query(q): Query<Vec<(String, String)>>| async move {
                    let hit = q.iter().any(|(_, v)| v.to_lowercase().contains("bonanza"));
                    if q.iter()
                        .any(|(_, v)| v.to_lowercase().contains("slow show"))
                    {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                    Json(if hit {
                        json!([{"show": {"id": 7, "name": "Bonanza",
                            "language": "English", "premiered": "1959-09-12"}}])
                    } else {
                        json!([])
                    })
                }),
            )
            .route(
                "/shows/7/episodebynumber",
                get(|Query(q): Query<Vec<(String, String)>>| async move {
                    let n: Vec<&str> = q.iter().map(|(_, v)| v.as_str()).collect();
                    let title = if n == ["1", "1"] {
                        "A Rose for Lotta"
                    } else {
                        "Other"
                    };
                    Json::<Value>(json!({"name": title, "airdate": "2026-07-11"}))
                }),
            );
        // TMDB answers only with the key and in German.
        let german = |q: &Vec<(String, String)>| {
            q.contains(&("api_key".into(), "k".into()))
                && q.contains(&("language".into(), "de".into()))
        };
        let tvmaze = tvmaze
            .route(
                "/3/search/tv",
                get(move |Query(q): Query<Vec<(String, String)>>| async move {
                    Json(if german(&q) {
                        json!({"results": [{"id": 9, "name": "Bonanza",
                            "first_air_date": "1959-09-12"}]})
                    } else {
                        json!({"results": []})
                    })
                }),
            )
            .route(
                "/3/tv/9/season/1/episode/1",
                get(|| async {
                    Json(json!({"name": "Eine Falle für Little Joe", "air_date": "1959-09-12"}))
                }),
            )
            .route(
                "/3/search/movie",
                get(move |Query(q): Query<Vec<(String, String)>>| async move {
                    Json(if german(&q) {
                        json!({"results": [{"title": "Nosferatu, eine Symphonie des Grauens", "release_date": "1922-02-16"}]})
                    } else {
                        json!({"results": []})
                    })
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tvmaze_url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, tvmaze).await.unwrap() });

        let db = holsdir::db::connect(&dir.join("data")).await.unwrap();
        let mut cfg = EngineConfig::new(dir.join("downloads"), Vault::from_key(&[5; 32]));
        if !live {
            cfg.tmdb_url = tvmaze_url.clone();
            cfg.tvmaze_url = tvmaze_url;
        }
        cfg.sevenzip = None;
        cfg.mediainfo = None; // tags from the release name: deterministic
        let engine = Engine::start(db, Bus::new(), cfg).await.unwrap();
        let settings = Settings {
            organize: true,
            movies_dir: Some(dir.join("media/Movies").display().to_string()),
            series_dir: Some(dir.join("media/Series").display().to_string()),
            unsorted_dir: Some(dir.join("media/Unsorted").display().to_string()),
            organize_language: language.map(String::from),
            tmdb_api_key: tmdb_key.map(String::from),
            // Readable paths for the assertions; the defaults are covered by organize::tests.
            movie_template: "{title} ({year})/{title} ({year})".into(),
            series_template: "{show}/Season {season:02}/{show} - {sxe}{ - episode_title}".into(),
            ..engine.settings()
        };
        engine.update_settings(settings).await.unwrap();
        Self { dir, engine, files }
    }

    async fn add(&self, name: &str, files: &[&str], organize: Option<bool>) -> PackageView {
        let urls = files
            .iter()
            .map(|f| format!("http://{}/file/2000/{f}", self.files))
            .collect();
        let intake = Intake {
            urls,
            name: Some(name.into()),
            autostart: Some(true),
            organize,
            ..Default::default()
        };
        self.engine
            .add_links(intake)
            .await
            .unwrap()
            .packages
            .remove(0)
    }

    async fn wait(&self, id: &str, done: impl Fn(&PackageView) -> bool) -> PackageView {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let p = self.engine.package(id).await.unwrap();
            if done(&p) {
                return p;
            }
            assert!(Instant::now() < deadline, "timed out: {p:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn media(&self) -> PathBuf {
        self.dir.join("media")
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn organized(p: &PackageView) -> bool {
    matches!(
        p.organize_status,
        Some(OrganizeStatus::Done | OrganizeStatus::Partial | OrganizeStatus::Failed)
    )
}

fn files_under(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.push(p.strip_prefix(base).unwrap().display().to_string());
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[tokio::test]
async fn episode_movie_and_unsorted() {
    let env = Env::new("all", None).await;

    let ep = "Bonanza.S01E01.German.DL.720p.WEB.h264-GRP";
    let p = env
        .add(
            ep,
            &[
                &format!("{ep}.mkv"),
                &format!("{ep}.de.srt"),
                "bonanza-sample.mkv",
                "grp.nfo",
            ],
            None,
        )
        .await;
    let p = env.wait(&p.id, organized).await;
    assert_eq!(
        p.organize_status,
        Some(OrganizeStatus::Done),
        "{:?}",
        p.organize_note
    );
    // No TMDB key: the episode title comes from TVmaze (English).
    let base = "Series/Bonanza/Season 01/Bonanza - S01E01 - A Rose for Lotta";
    assert_eq!(
        files_under(&env.media()),
        [format!("{base}.de.srt"), format!("{base}.mkv")]
    );
    assert!(
        !env.dir.join("downloads").join(&p.dir_name).exists(),
        "package folder with sample and nfo is removed"
    );
    // History: where it was downloaded and what went where.
    let downloaded = env.dir.join("downloads").join(&p.dir_name);
    assert_eq!(
        p.download_path.as_deref(),
        Some(downloaded.to_str().unwrap())
    );
    assert!(p.folder_removed);
    assert_eq!(p.moves.len(), 2);
    let mkv = p.moves.iter().find(|m| m.target.ends_with(".mkv")).unwrap();
    assert_eq!(
        mkv.source,
        downloaded.join(format!("{ep}.mkv")).display().to_string()
    );
    assert_eq!(mkv.size, Some(2000));
    assert!(!mkv.unsorted);

    // The user already has this movie: theirs stays as it is, ours goes next to it.
    let users = env
        .media()
        .join("Movies/Nosferatu (1922)/Nosferatu (1922).mkv");
    std::fs::create_dir_all(users.parent().unwrap()).unwrap();
    std::fs::write(&users, b"the user's own copy").unwrap();
    let movie = "Nosferatu.1922.German.1080p.BluRay.x264-GRP";
    let p = env.add(movie, &[&format!("{movie}.mkv")], None).await;
    let p = env.wait(&p.id, organized).await;
    assert_eq!(p.organize_status, Some(OrganizeStatus::Done));
    assert_eq!(std::fs::read(&users).unwrap(), b"the user's own copy");
    assert!(
        env.media()
            .join("Movies/Nosferatu (1922)/Nosferatu (1922) (2).mkv")
            .is_file()
    );

    // Unrecognisable: unsorted, flagged as partial.
    let p = env.add("holiday", &["a461ddf036116c25.mkv"], None).await;
    let p = env.wait(&p.id, organized).await;
    assert_eq!(p.organize_status, Some(OrganizeStatus::Partial));
    assert!(env.media().join("Unsorted/a461ddf036116c25.mkv").is_file());

    // Opted out per package: stays in the download folder.
    let p = env
        .add(
            "Other.Movie.2020.720p",
            &["Other.Movie.2020.720p.mkv"],
            Some(false),
        )
        .await;
    let p = env.wait(&p.id, |p| p.finished_at.is_some()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let p = env.engine.package(&p.id).await.unwrap();
    assert_eq!(p.organize_status, None);
    assert!(env.dir.join("downloads").join(&p.dir_name).is_dir());

    // ...until organized by hand.
    env.engine.organize_package(&p.id).await.unwrap();
    let p = env.wait(&p.id, organized).await;
    assert_eq!(p.organize_status, Some(OrganizeStatus::Done));
    assert!(
        env.media()
            .join("Movies/Other Movie (2020)/Other Movie (2020).mkv")
            .is_file()
    );
}

/// One library can't be written: the rest is moved, and nothing that wasn't is deleted.
#[tokio::test]
async fn failed_move_keeps_the_rest() {
    let env = Env::new("blocked", None).await;
    // A file where the movie folder should be.
    std::fs::create_dir_all(env.media()).unwrap();
    let movies = env.media().join("Movies");
    let _ = std::fs::remove_dir_all(&movies);
    std::fs::write(&movies, b"").unwrap();
    let (movie, ep) = ("Nosferatu.1922.720p.mkv", "Bonanza.S01E01.720p.mkv");
    let p = env.add("Both", &[movie, ep], None).await;
    let p = env.wait(&p.id, organized).await;
    assert_eq!(p.organize_status, Some(OrganizeStatus::Failed));
    let note = p.organize_note.clone().unwrap();
    assert!(note.contains(movie) && !note.contains(ep), "{note}");
    assert_eq!(p.moves.len(), 1, "the episode is moved and recorded");
    assert!(env.dir.join("downloads/Both").join(movie).is_file());

    std::fs::remove_file(&movies).unwrap();
    env.engine.organize_package(&p.id).await.unwrap();
    let p = env
        .wait(&p.id, |p| p.organize_status == Some(OrganizeStatus::Done))
        .await;
    assert_eq!(p.moves.len(), 2);
    assert!(p.folder_removed);
}

#[tokio::test]
async fn english_names_and_name_clashes() {
    let env = Env::new("english", Some("en")).await;
    let ep = "bonanza.s01e01.720p.web.h264-grp";
    for _ in 0..2 {
        let p = env.add(ep, &[&format!("{ep}.mkv")], None).await;
        env.wait(&p.id, organized).await;
    }
    let dir = "Series/Bonanza/Season 01";
    assert_eq!(
        files_under(&env.media()),
        [
            format!("{dir}/Bonanza - S01E01 - A Rose for Lotta (2).mkv"),
            format!("{dir}/Bonanza - S01E01 - A Rose for Lotta.mkv"),
        ],
        "English: the looked-up show name; a second copy never overwrites"
    );
}

#[tokio::test]
async fn tmdb_names_in_the_release_language() {
    let env = Env::with_tmdb("tmdb", None, Some("k")).await;
    let ep = "Bonanza.S01E01.German.DL.720p.WEB.h264-GRP";
    let p = env.add(ep, &[&format!("{ep}.mkv")], None).await;
    env.wait(&p.id, organized).await;
    let movie = "Nosferatu.1922.German.1080p.BluRay.x264-GRP";
    let p = env.add(movie, &[&format!("{movie}.mkv")], None).await;
    env.wait(&p.id, organized).await;
    assert_eq!(
        files_under(&env.media()),
        [
            "Movies/Nosferatu, eine Symphonie des Grauens (1922)/Nosferatu, eine Symphonie des Grauens (1922).mkv",
            "Series/Bonanza/Season 01/Bonanza - S01E01 - Eine Falle für Little Joe.mkv",
        ]
    );
}

/// Real lookups: `HOLSDIR_TMDB_KEY=... cargo test -p holsdir --test organize -- --ignored`
#[tokio::test]
#[ignore]
async fn live_lookups() {
    let key = std::env::var("HOLSDIR_TMDB_KEY").ok();
    if key.is_none() {
        eprintln!("no HOLSDIR_TMDB_KEY: only the TVmaze part runs");
    }

    // Without a key: TVmaze, English; the show name is spelled as TVmaze has it.
    let env = Env::live("live-tvmaze", None).await;
    let ep = "bonanza.s01e01.720p.web.h264-grp";
    let p = env.add(ep, &[&format!("{ep}.mkv")], None).await;
    let p = env.wait(&p.id, organized).await;
    assert_eq!(
        p.organize_status,
        Some(OrganizeStatus::Done),
        "{:?}",
        p.organize_note
    );
    assert_eq!(
        files_under(&env.media()),
        ["Series/Bonanza/Season 01/Bonanza - S01E01 - A Rose for Lotta (Pilot).mkv"]
    );

    let Some(key) = key else { return };
    // With a key: TMDB, in the release's language.
    let env = Env::live("live-tmdb", Some(&key)).await;
    for name in [
        "Bonanza.S01E01.German.DL.720p.WEB.h264-GRP",
        "Nosferatu.1922.German.1080p.BluRay.x264-GRP",
    ] {
        let p = env.add(name, &[&format!("{name}.mkv")], None).await;
        let p = env.wait(&p.id, organized).await;
        assert_eq!(
            p.organize_status,
            Some(OrganizeStatus::Done),
            "{name}: {:?}",
            p.organize_note
        );
    }
    let files = files_under(&env.media());
    eprintln!("{files:#?}");
    assert_eq!(
        files,
        [
            "Movies/Nosferatu, eine Symphonie des Grauens (1922)/Nosferatu, eine Symphonie des Grauens (1922).mkv",
            "Series/Bonanza/Season 01/Bonanza - S01E01 - Eine Falle für Little Joe.mkv",
        ]
    );
}

/// Redownloading stops the organize run of the old files. Left running, it moved the new video
/// and deleted the folder the rest was still downloading into.
#[tokio::test]
async fn redownload_stops_organizing() {
    let env = Env::new("redownload", None).await;
    let files = ["Slow.Show.S01E01.720p.mkv", "z.bin?norange=1&rate=700"];
    let p = env.add("Slow.Show.S01E01", &files, None).await;
    let running = |p: &PackageView| p.organize_status == Some(OrganizeStatus::Running);
    env.wait(&p.id, running).await;
    let started = Instant::now();
    env.engine.redownload_package(&p.id, true).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "waited for the lookup instead of stopping it"
    );

    // Past the old run's lookup, with the second file still downloading.
    tokio::time::sleep(Duration::from_millis(2300)).await;
    let now = env.engine.package(&p.id).await.unwrap();
    assert_eq!(now.organize_status, None);
    assert!(now.finished_at.is_none() && now.moves.is_empty());
    assert!(env.dir.join("downloads/Slow.Show.S01E01").exists());

    let p = env.wait(&p.id, organized).await;
    assert_eq!(p.organize_status, Some(OrganizeStatus::Done));
    assert_eq!(p.moves.len(), 1);
}
