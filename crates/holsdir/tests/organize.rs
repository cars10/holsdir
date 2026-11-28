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
                    let hit = q.iter().any(|(_, v)| v.to_lowercase().contains("dexter"));
                    Json(if hit {
                        json!([{"show": {"id": 7, "name": "Dexter: Resurrection",
                            "language": "English", "premiered": "2025-07-11"}}])
                    } else {
                        json!([])
                    })
                }),
            )
            .route(
                "/shows/7/episodebynumber",
                get(|Query(q): Query<Vec<(String, String)>>| async move {
                    let n: Vec<&str> = q.iter().map(|(_, v)| v.as_str()).collect();
                    let title = if n == ["2", "1"] {
                        "A Beautiful Day"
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
                        json!({"results": [{"id": 9, "name": "Dexter: Wiedererwachen",
                            "first_air_date": "2025-07-11"}]})
                    } else {
                        json!({"results": []})
                    })
                }),
            )
            .route(
                "/3/tv/9/season/2/episode/1",
                get(|| async {
                    Json(json!({"name": "Ein schöner Tag", "air_date": "2026-07-11"}))
                }),
            )
            .route(
                "/3/search/movie",
                get(move |Query(q): Query<Vec<(String, String)>>| async move {
                    Json(if german(&q) {
                        json!({"results": [{"title": "Der Yeti", "release_date": "2026-03-01"}]})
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
            media_dir: Some(dir.join("media").display().to_string()),
            organize_language: language.map(String::from),
            tmdb_api_key: tmdb_key.map(String::from),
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

    let ep = "Dexter.Resurrection.S02E01.German.DL.720p.WEB.h264-WvF";
    let p = env
        .add(
            ep,
            &[
                &format!("{ep}.mkv"),
                &format!("{ep}.de.srt"),
                "dexter-sample.mkv",
                "wvf.nfo",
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
    // German release: TVmaze's English show name isn't used, its episode title is.
    let base =
        "Series/Dexter Resurrection/Season 02/Dexter Resurrection - S02E01 - A Beautiful Day";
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

    let movie = "The.Yeti.2026.German.DL.1080p.WEB.x264-NEXUS";
    let p = env.add(movie, &[&format!("{movie}.mkv")], None).await;
    let p = env.wait(&p.id, organized).await;
    assert_eq!(p.organize_status, Some(OrganizeStatus::Done));
    assert!(
        env.media()
            .join("Movies/The Yeti (2026)/The Yeti (2026).mkv")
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

#[tokio::test]
async fn english_names_and_name_clashes() {
    let env = Env::new("english", Some("en")).await;
    let ep = "Dexter.Resurrection.S02E01.720p.WEB.h264-WvF";
    for _ in 0..2 {
        let p = env.add(ep, &[&format!("{ep}.mkv")], None).await;
        env.wait(&p.id, organized).await;
    }
    let dir = "Series/Dexter - Resurrection/Season 02";
    assert_eq!(
        files_under(&env.media()),
        [
            format!("{dir}/Dexter - Resurrection - S02E01 - A Beautiful Day (2).mkv"),
            format!("{dir}/Dexter - Resurrection - S02E01 - A Beautiful Day.mkv"),
        ],
        "English: the looked-up show name; a second copy never overwrites"
    );
}

#[tokio::test]
async fn tmdb_names_in_the_release_language() {
    let env = Env::with_tmdb("tmdb", None, Some("k")).await;
    let ep = "Dexter.Wiedererwachen.S02E01.German.DL.720p.WEB.h264-WvF";
    let p = env.add(ep, &[&format!("{ep}.mkv")], None).await;
    env.wait(&p.id, organized).await;
    let movie = "The.Yeti.2026.German.DL.1080p.WEB.x264-NEXUS";
    let p = env.add(movie, &[&format!("{movie}.mkv")], None).await;
    env.wait(&p.id, organized).await;
    assert_eq!(
        files_under(&env.media()),
        [
            "Movies/Der Yeti (2026)/Der Yeti (2026).mkv",
            "Series/Dexter - Wiedererwachen/Season 02/Dexter - Wiedererwachen - S02E01 - Ein schöner Tag.mkv",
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

    // Without a key: TVmaze, English.
    let env = Env::live("live-tvmaze", None).await;
    let ep = "Breaking.Bad.S01E01.720p.WEB.h264-GRP";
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
        ["Series/Breaking Bad/Season 01/Breaking Bad - S01E01 - Pilot.mkv"]
    );

    let Some(key) = key else { return };
    // With a key: TMDB, in the release's language.
    let env = Env::live("live-tmdb", Some(&key)).await;
    for name in [
        "Breaking.Bad.S01E01.German.DL.720p.WEB.h264-GRP",
        "Dexter.Wiedererwachen.S01E01.German.DL.720p.WEB.h264-WvF",
        "The.Yeti.2026.German.DL.1080p.WEB.x264-NEXUS",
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
    assert!(files.contains(
        &"Series/Breaking Bad/Season 01/Breaking Bad - S01E01 - Der Einstieg.mkv".into()
    ));
    assert!(files.contains(&"Movies/The Yeti (2026)/The Yeti (2026).mkv".into()));
    assert!(
        files.iter().any(|f| f.starts_with(
            "Series/Dexter - Wiedererwachen/Season 01/Dexter - Wiedererwachen - S01E01 - "
        )),
        "German show name and an episode title from TMDB"
    );
}
