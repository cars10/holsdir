//! Organizing: once a package finished (downloaded and extracted), its videos and their
//! subtitles are renamed into the media library and the package folder is removed.
//!
//! Per video: recognise it from its name (file, folders, package), read quality from the file
//! (MediaInfo), look up proper names (TMDB/TVmaze), render the movie/series/unsorted template.

pub mod lookup;
pub mod probe;
pub mod release;
pub mod template;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::db::packages as db;
use crate::model::{LogLevel, OrganizeStatus, PackageView};
use crate::settings::{Cleanup, Settings};

use crate::engine::{Inner, extract, guard, hooks};
use lookup::Lookup;
use probe::MediaInfo;
use release::{Kind, Release};
use template::Vars;

const VIDEO: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "wmv", "ts", "m2ts", "webm", "mpg", "mpeg",
];
const SUBTITLES: &[&str] = &["srt", "ass", "ssa", "sub", "idx", "sup", "vtt"];

const CANCELLED: &str = "cancelled";

#[derive(Default)]
pub(crate) struct OrganizeState {
    pub notify: Arc<Notify>,
    /// The package being organized, and its stop signal.
    running: Mutex<Option<(String, CancellationToken)>>,
}

/// Stops the package's organize run and waits until it ended. For when its folder goes: the run
/// would otherwise move files of, and then delete, whatever takes the folder's place.
pub(crate) async fn cancel_package(e: &Inner, package_id: &str) {
    let running = || {
        let running = e.organize.running.lock().unwrap();
        running.clone().filter(|(id, _)| id == package_id)
    };
    if let Some((_, cancel)) = running() {
        cancel.cancel();
        extract::wait_stopped(package_id, "organizing", || running().is_some()).await;
    }
}

pub(crate) fn enabled(e: &Inner, p: &PackageView) -> bool {
    p.organize.unwrap_or_else(|| e.settings().organize)
}

/// Called when a package finished cleanly; queues it if organizing is on for it.
pub(crate) async fn queue(e: &Inner, p: &PackageView) {
    if enabled(e, p)
        && db::queue_organize(&e.db, &p.id, false)
            .await
            .unwrap_or(false)
    {
        e.emit_package(&p.id).await;
        e.organize.notify.notify_one();
    }
}

/// Runs queued packages one at a time; runs until the engine is dropped.
pub(crate) async fn worker(engine: Weak<Inner>) {
    let Some(notify) = engine.upgrade().map(|e| e.organize.notify.clone()) else {
        return;
    };
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        {
            let Some(e) = engine.upgrade() else { return };
            for id in db::organize_pending(&e.db).await.unwrap_or_default() {
                // Before the claim: whoever resets the package after it finds the run here.
                let cancel = CancellationToken::new();
                *e.organize.running.lock().unwrap() = Some((id.clone(), cancel.clone()));
                if db::claim_organize(&e.db, &id).await.unwrap_or(false) {
                    run(&e, &id, &cancel).await;
                }
                *e.organize.running.lock().unwrap() = None;
            }
        }
        tokio::select! {
            _ = notified => {}
            _ = tokio::time::sleep(Duration::from_secs(60)) => {}
        }
    }
}

struct Moved {
    from: PathBuf,
    to: PathBuf,
    size: Option<i64>,
    unsorted: bool,
    /// What the file was taken for, for the log: `movie "Nosferatu" (1922)`.
    what: String,
}

async fn run(e: &Inner, id: &str, cancel: &CancellationToken) {
    let Ok(Some(p)) = db::get_package(&e.db, id).await else {
        return;
    };
    e.emit_package(id).await;
    e.log(Some(id), LogLevel::Info, "organizing").await;
    let result = organize(e, &p, cancel).await;
    // The package was removed or starts over: nothing to report.
    if cancel.is_cancelled() {
        return;
    }
    // Report on everything moved for the package, including archives organized early.
    let p = db::get_package(&e.db, id).await.ok().flatten().unwrap_or(p);
    let (status, note) = match result {
        Ok(()) if p.moves.is_empty() => (
            OrganizeStatus::Done,
            "no video files; nothing moved".to_string(),
        ),
        Ok(()) => {
            let unsorted = p.moves.iter().filter(|m| m.unsorted).count();
            let first = p.moves.iter().find(|m| !m.unsorted).unwrap_or(&p.moves[0]);
            // One file: its full path, so the log says where it is.
            let place = match p.moves.len() {
                1 => first.target.clone(),
                _ => Path::new(&first.target)
                    .parent()
                    .map(|d| d.display().to_string())
                    .unwrap_or_default(),
            };
            let note = match (p.moves.len(), unsorted) {
                (n, 0) => format!("{n} file(s) → {place}"),
                (n, u) if u == n => format!("{n} file(s) not recognised → {place}"),
                (n, u) => format!("{n} file(s) → {place}; {u} not recognised (unsorted)"),
            };
            let targets: Vec<&str> = p.moves.iter().map(|m| m.target.as_str()).collect();
            hooks::fire(
                e,
                "package_organized",
                Some(&p),
                &[("targets", targets.join("\n"))],
            );
            let status = if unsorted > 0 {
                OrganizeStatus::Partial
            } else {
                OrganizeStatus::Done
            };
            (status, note)
        }
        Err(msg) => {
            let reason = format!("organizing failed: {msg}");
            hooks::fire(e, "package_failed", Some(&p), &[("reason", reason)]);
            (OrganizeStatus::Failed, msg)
        }
    };
    let (level, verb) = match status {
        OrganizeStatus::Failed => (LogLevel::Error, "organizing failed"),
        OrganizeStatus::Partial => (LogLevel::Warn, "organized"),
        _ => (LogLevel::Info, "organized"),
    };
    e.log(Some(id), level, &format!("{verb}: {note}")).await;
    if let Err(err) = db::set_organize_status(&e.db, id, status, Some(&note)).await {
        tracing::error!(package = id, "{err}");
    }
    e.emit_package(id).await;
}

/// The package folder, and the extraction folder if that is elsewhere and ours; those that exist
/// and pass the guard. Only these are searched, and deleted afterwards.
async fn roots(e: &Inner, p: &PackageView) -> Vec<PathBuf> {
    let mut roots = e.package_roots(p).await;
    roots.retain(|r| r.is_dir());
    roots
}

async fn organize(e: &Inner, p: &PackageView, cancel: &CancellationToken) -> Result<(), String> {
    let s = e.settings();
    let roots = roots(e, p).await;
    if roots.is_empty() {
        return Err("package folder not found (removed or organized already?)".into());
    }
    let walk_roots = roots.clone();
    let files = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        for root in &walk_roots {
            walk(root, &mut out);
        }
        out
    })
    .await
    .map_err(|e| e.to_string())?;

    let (moved, problems) = place(e, &s, p, &roots, &files, cancel).await;
    record(e, &p.id, &moved, cancel).await;
    // Before the folder goes: what couldn't be moved is still in it.
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }

    // What's left is samples, nfo files and the like; Keep means the user wants the archives.
    let anything_moved = !moved.is_empty() || !p.moves.is_empty();
    if anything_moved && s.extract_cleanup != Cleanup::Keep && !extract::has_unextracted(p) {
        let mut removed = true;
        for root in &roots {
            if cancel.is_cancelled() {
                return Err(CANCELLED.into());
            }
            let (level, msg) = match e.remove_package_dir(root, p).await {
                Ok(()) => (
                    LogLevel::Info,
                    format!("deleted {} (leftovers after organizing)", root.display()),
                ),
                Err(err) => {
                    removed = false;
                    (
                        LogLevel::Warn,
                        format!("deleting {} failed: {err}", root.display()),
                    )
                }
            };
            e.log(Some(&p.id), level, &msg).await;
        }
        if removed {
            let _ = db::set_folder_removed(&e.db, &p.id).await;
        }
    }
    Ok(())
}

/// Organizes the videos one archive produced right after extracting it, while the rest of the
/// package is still downloading. The package's own organize run later handles what's left and
/// cleans up. Failures are only logged: that later run tries again.
pub(crate) async fn early(
    e: &Inner,
    p: &PackageView,
    out: &Path,
    entries: &[String],
    cancel: &CancellationToken,
) {
    if !enabled(e, p) {
        return;
    }
    let s = e.settings();
    // Fresh: `p` was loaded before this archive was extracted.
    let Ok(Some(p)) = db::get_package(&e.db, &p.id).await else {
        return;
    };
    let p = &p;
    let roots = roots(e, p).await;
    if !roots.iter().any(|r| r == out) {
        return;
    }
    let files: Vec<PathBuf> = entries
        .iter()
        .map(|x| out.join(x))
        .filter(|f| f.is_file())
        .collect();
    let (moved, problems) = place(e, &s, p, &roots, &files, cancel).await;
    if !moved.is_empty() {
        record(e, &p.id, &moved, cancel).await;
        e.emit_package(&p.id).await;
    }
    if cancel.is_cancelled() {
        return;
    }
    for msg in problems {
        let msg = format!("organize (early): {msg}");
        e.log(Some(&p.id), LogLevel::Warn, &msg).await;
    }
}

/// Logs the moves, and stores them unless the package starts over: they aren't of its new files.
async fn record(e: &Inner, id: &str, moved: &[Moved], cancel: &CancellationToken) {
    for m in moved {
        if !cancel.is_cancelled() {
            let _ = db::add_move(
                &e.db,
                id,
                &m.from.display().to_string(),
                &m.to.display().to_string(),
                m.size,
                m.unsorted,
            )
            .await;
        }
        e.log(
            Some(id),
            LogLevel::Info,
            &format!(
                "moved {} ({}) → {}",
                m.from.display(),
                m.what,
                m.to.display()
            ),
        )
        .await;
    }
}

/// Moves the videos among `files` (and their subtitles) to where the templates say. Returns what
/// was moved, and why the rest wasn't.
async fn place(
    e: &Inner,
    s: &Settings,
    p: &PackageView,
    roots: &[PathBuf],
    files: &[PathBuf],
    cancel: &CancellationToken,
) -> (Vec<Moved>, Vec<String>) {
    let videos: Vec<&PathBuf> = files
        .iter()
        .filter(|f| has_ext(f, VIDEO) && !is_sample(f, roots))
        .collect();
    let subtitles: Vec<&PathBuf> = files.iter().filter(|f| has_ext(f, SUBTITLES)).collect();

    let mut lookup = Lookup::new(
        &e.client,
        &e.tvmaze_url,
        &e.tmdb_url,
        s.tmdb_api_key.as_deref(),
    );
    let mut moved = Vec::new();
    let mut problems = Vec::new();
    for video in videos {
        if cancel.is_cancelled() {
            problems.push(CANCELLED.into());
            break;
        }
        if let Err(msg) = place_video(
            e,
            s,
            p,
            roots,
            video,
            &subtitles,
            &mut lookup,
            &mut moved,
            &mut problems,
            cancel,
        )
        .await
        {
            problems.push(msg);
        }
    }
    // A missing library folder says the same for every video.
    problems.dedup();
    // A failed lookup only costs the nicer names: worth a warning, not a failure.
    for problem in lookup.problems() {
        e.log(Some(&p.id), LogLevel::Warn, &problem).await;
    }
    (moved, problems)
}

#[allow(clippy::too_many_arguments)]
async fn place_video(
    e: &Inner,
    s: &Settings,
    p: &PackageView,
    roots: &[PathBuf],
    video: &Path,
    subtitles: &[&PathBuf],
    lookup: &mut Lookup<'_>,
    moved: &mut Vec<Moved>,
    problems: &mut Vec<String>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let shown = video.file_name().unwrap_or_default().to_string_lossy();
    if size_of(video).await == Some(0) {
        return Err(format!("{shown} is empty (0 bytes)"));
    }
    let root = roots
        .iter()
        .find(|r| video.starts_with(r))
        .or(roots.first())
        .map(PathBuf::as_path)
        .unwrap_or(Path::new("/"));
    let release = recognise(video, root, p);
    let lang = s
        .organize_language
        .clone()
        .or(release.language.map(String::from))
        .unwrap_or_else(|| "en".into());
    let named = async {
        let info = match &e.mediainfo {
            Some(probe) => probe.probe(video).await.unwrap_or_default(),
            None => MediaInfo::default(),
        };
        names(lookup, s, p, video, &release, &info, &lang).await
    };
    let (vars, (name, dir, template)) = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(CANCELLED.into()),
        n = named => n,
    };
    let what = describe(&release, &vars);
    let base = template::render(template, &vars)?;
    let base = match (base.is_absolute(), dir) {
        (true, _) => base,
        (false, Some(dir)) => Path::new(dir).join(base),
        (false, None) => {
            return Err(format!("set the {name} folder in Settings → Organize"));
        }
    };
    // The package folder is deleted afterwards: nothing may be organized into it.
    if let Some(root) = roots.iter().find(|r| base.starts_with(r)) {
        return Err(format!(
            "target {} is inside the package folder {}",
            base.display(),
            root.display()
        ));
    }
    let ext = video
        .extension()
        .map(|x| x.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let to = move_file(video, &with_suffix(&base, &format!(".{ext}")), cancel)
        .await
        .map_err(|err| {
            let dir = base.parent().unwrap_or(&base);
            format!("can't move {shown} to {}: {err}", dir.display())
        })?;
    let unsorted = release.kind == Kind::Unknown;
    // Subtitles named like the video (`Movie.de.srt` next to `Movie.mkv`) follow it.
    let stem = file_stem(video);
    let final_base = to.with_extension("");
    for sub in subtitles.iter().filter(|s| file_stem(s).starts_with(&stem)) {
        let rest = &file_stem(sub)[stem.len()..];
        let ext = sub
            .extension()
            .map(|x| x.to_string_lossy())
            .unwrap_or_default();
        let target = with_suffix(&final_base, &format!("{rest}.{ext}"));
        match move_file(sub, &target, cancel).await {
            Ok(to) => moved.push(Moved {
                size: size_of(&to).await,
                from: (*sub).clone(),
                to,
                unsorted,
                what: "subtitles".into(),
            }),
            Err(err) => {
                // The next run no longer knows which video it belongs to.
                problems.push(format!(
                    "can't move subtitles {}: {err}; copy them yourself, organizing again deletes them",
                    sub.display()
                ));
            }
        }
    }
    moved.push(Moved {
        size: size_of(&to).await,
        from: video.to_path_buf(),
        to,
        unsorted,
        what,
    });
    Ok(())
}

/// `movie "Nosferatu" (1922)`, `episode "Bonanza" S01E01`, `not recognised (unsorted)`.
fn describe(r: &Release, v: &Vars) -> String {
    let get = |k: &str| v.get(k).map(String::as_str).unwrap_or_default();
    let year = match get("year") {
        "" => String::new(),
        y => format!(" ({y})"),
    };
    match r.kind {
        Kind::Movie => format!("movie \"{}\"{year}", get("title")),
        Kind::Episode => format!("episode \"{}\" {}", get("show"), get("sxe")),
        Kind::Unknown => "not recognised (unsorted)".into(),
    }
}

/// The file's own name first, then its folders (closest first), then the package.
fn recognise(video: &Path, root: &Path, p: &PackageView) -> Release {
    let mut names = vec![file_stem(video)];
    if let Ok(rel) = video.strip_prefix(root) {
        let mut dir = rel.parent();
        while let Some(d) = dir.filter(|d| !d.as_os_str().is_empty()) {
            names.push(
                d.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            );
            dir = d.parent();
        }
    }
    names.push(p.name.clone());
    names.push(p.dir_name.clone());
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    release::best(&refs)
}

/// Template values for one video, and the library (name, folder, template) it goes to.
async fn names<'s>(
    lookup: &mut Lookup<'_>,
    s: &'s Settings,
    p: &PackageView,
    video: &Path,
    r: &Release,
    info: &MediaInfo,
    lang: &str,
) -> (Vars, (&'static str, Option<&'s str>, &'s str)) {
    let mut v = Vars::new();
    let mut title = r.title.clone();
    let mut year = r.year;
    let library = match r.kind {
        Kind::Episode => {
            if let Some(show) = lookup.show(&r.title, r.year, lang).await {
                title = show.name;
                year = year.or(show.year);
            }
            let season = r.season.unwrap_or(1);
            let mut eps = Vec::new();
            for n in &r.episodes {
                eps.push(lookup.episode(&r.title, r.year, lang, season, *n).await);
            }
            let ep_titles: Vec<String> = eps.iter().filter_map(|e| e.title.clone()).collect();
            v.insert("season", season.to_string());
            v.insert(
                "episode",
                r.episodes.first().copied().unwrap_or(0).to_string(),
            );
            let mut sxe = format!("S{season:02}");
            for n in &r.episodes {
                let sep = if sxe.len() > 3 { "-" } else { "" };
                sxe.push_str(&format!("{sep}E{n:02}"));
            }
            v.insert("sxe", sxe);
            v.insert("episode_title", ep_titles.join(" & "));
            v.insert(
                "airdate",
                eps.first()
                    .and_then(|e| e.airdate.clone())
                    .unwrap_or_default(),
            );
            v.insert("show", title.clone());
            1
        }
        Kind::Movie => {
            if let Some(m) = lookup.movie(&r.title, r.year, lang).await {
                title = m.name;
                year = m.year;
            }
            0
        }
        Kind::Unknown => 2,
    };
    let library = s.libraries()[library];
    let resolution = info
        .resolution
        .clone()
        .or(r.resolution.clone())
        .unwrap_or_default();
    let acodec = info.acodec.clone().or(r.acodec.clone()).unwrap_or_default();
    let channels = info
        .channels
        .clone()
        .or(r.channels.clone())
        .unwrap_or_default();
    v.insert("initial", initial(&title));
    v.insert("title", title);
    v.insert("year", year.map(|y| y.to_string()).unwrap_or_default());
    v.insert(
        "hd",
        match resolution.as_str() {
            "2160p" => "UHD",
            "1080p" | "720p" => "HD",
            "" => "",
            _ => "SD",
        }
        .into(),
    );
    v.insert("resolution", resolution);
    v.insert(
        "hdr",
        info.hdr.clone().or(r.hdr.clone()).unwrap_or_default(),
    );
    v.insert(
        "vcodec",
        info.vcodec.clone().or(r.vcodec.clone()).unwrap_or_default(),
    );
    v.insert("audio", format!("{acodec} {channels}").trim().to_string());
    v.insert("acodec", acodec);
    v.insert("channels", channels);
    v.insert("source", r.source.clone().unwrap_or_default());
    v.insert("group", r.group.clone().unwrap_or_default());
    v.insert("lang", lang.to_string());
    v.insert(
        "language",
        release::LANGUAGES
            .iter()
            .find(|(c, _)| *c == lang)
            .map(|(_, n)| n.to_string())
            .unwrap_or_default(),
    );
    v.insert("filename", file_stem(video));
    v.insert("package", p.name.clone());
    (v, library)
}

/// Example paths for the three templates, for the settings page.
/// Takes the (folder, template) of movies, series and unsorted.
pub fn preview(libraries: [(Option<&str>, &str); 3]) -> [Result<String, String>; 3] {
    let sample = |pairs: &[(&'static str, &str)]| -> Vars {
        pairs.iter().map(|(k, v)| (*k, v.to_string())).collect()
    };
    let common = [
        ("resolution", "1080p"),
        ("hd", "HD"),
        ("hdr", ""),
        ("vcodec", "AVC"),
        ("acodec", "EAC3"),
        ("channels", "5.1"),
        ("audio", "EAC3 5.1"),
        ("source", "WEB"),
        ("lang", "de"),
        ("language", "German"),
    ];
    let movie = sample(
        &[
            &common[..],
            &[
                ("title", "Nosferatu"),
                ("year", "1922"),
                ("initial", "N"),
                ("group", "GRP"),
                ("filename", "nosferatu.1922.german.1080p.bluray.x264-grp"),
                ("package", "Nosferatu.1922.German.1080p.BluRay.x264-GRP"),
            ],
        ]
        .concat(),
    );
    let episode = sample(
        &[
            &common[..],
            &[
                ("title", "Bonanza"),
                ("show", "Bonanza"),
                ("year", "1959"),
                ("initial", "B"),
                ("season", "1"),
                ("episode", "1"),
                ("sxe", "S01E01"),
                ("episode_title", "A Rose for Lotta"),
                ("airdate", "1959-09-12"),
                ("group", "GRP"),
                ("filename", "Bonanza.S01E01.German.DL.1080p.WEB.h264-GRP"),
                ("package", "Bonanza.S01E01.German.DL.1080p.WEB.h264-GRP"),
            ],
        ]
        .concat(),
    );
    let unsorted = sample(&[("filename", "file"), ("package", "holiday clips")]);
    let render = |(dir, t): (Option<&str>, &str), v: &Vars| -> Result<String, String> {
        let p = template::render(t, v)?;
        let p = match (p.is_absolute(), dir) {
            (false, Some(d)) => Path::new(d).join(p),
            _ => p,
        };
        Ok(format!("{}.mkv", p.display()))
    };
    let [m, s, u] = libraries;
    [render(m, &movie), render(s, &episode), render(u, &unsorted)]
}

/// For A–Z folders: "The Kid" → "K", "2012" → "#".
fn initial(title: &str) -> String {
    let lower = title.to_lowercase();
    let rest = [
        "the ", "a ", "an ", "der ", "die ", "das ", "le ", "la ", "les ",
    ]
    .iter()
    .find_map(|a| lower.strip_prefix(a))
    .unwrap_or(&lower);
    match rest.chars().find(|c| c.is_alphanumeric()) {
        Some(c) if c.is_alphabetic() => c.to_uppercase().to_string(),
        Some(_) => "#".into(),
        None => String::new(),
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => walk(&path, out),
            Ok(t) if t.is_file() => out.push(path),
            _ => {}
        }
    }
}

fn has_ext(p: &Path, exts: &[&str]) -> bool {
    p.extension()
        .map(|x| exts.contains(&x.to_string_lossy().to_lowercase().as_str()))
        .unwrap_or(false)
}

/// `sample` as a word in the file name or a folder name below the package.
fn is_sample(p: &Path, roots: &[PathBuf]) -> bool {
    let rel = roots
        .iter()
        .find_map(|r| p.strip_prefix(r).ok())
        .unwrap_or(p);
    rel.components().any(|c| {
        c.as_os_str()
            .to_string_lossy()
            .to_lowercase()
            .split(|ch: char| !ch.is_alphanumeric())
            .any(|w| w == "sample")
    })
}

async fn size_of(p: &Path) -> Option<i64> {
    tokio::fs::metadata(p).await.ok().map(|m| m.len() as i64)
}

fn file_stem(p: &Path) -> String {
    p.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Appends to the file name (`with_extension` would cut at dots in titles like `Nosferatu.1922`).
fn with_suffix(base: &Path, suffix: &str) -> PathBuf {
    let mut s = base.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Moves without overwriting: a taken name gets " (2)", " (3)", ...
async fn move_file(
    src: &Path,
    target: &Path,
    cancel: &CancellationToken,
) -> std::io::Result<PathBuf> {
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let stem = target
        .file_stem()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let ext = target
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    for n in 1..1000 {
        let to = match n {
            1 => target.to_path_buf(),
            n => target.with_file_name(format!("{stem} ({n}){ext}")),
        };
        let res = match guard::rename_new(src, &to).await {
            // Another drive: copy, then delete the original.
            Err(err) if err.kind() == std::io::ErrorKind::CrossesDevices => {
                match guard::copy_new(src, &to, cancel).await {
                    Ok(()) => match tokio::fs::remove_file(src).await {
                        Ok(()) => return Ok(to),
                        // Take the copy back, or the next try would leave a second one. Only
                        // with the original still there: a network drive can report an error
                        // for a delete that worked.
                        Err(err) if tokio::fs::symlink_metadata(src).await.is_ok() => {
                            let _ = tokio::fs::remove_file(&to).await;
                            return Err(err);
                        }
                        Err(_) => return Ok(to),
                    },
                    Err(err) => Err(err),
                }
            }
            r => r,
        };
        match res {
            Ok(()) => return Ok(to),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::other("no free file name"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_templates_read_like_release_names() {
        let s = crate::Settings::default();
        let [movie, series, unsorted] = preview(s.libraries().map(|(_, d, t)| (d, t)));
        assert_eq!(
            movie.unwrap(),
            "/holsdir/media/Movies/Nosferatu.1922.1080p.WEB.AVC.EAC3.5.1.mkv"
        );
        assert_eq!(
            series.unwrap(),
            "/holsdir/media/Series/Bonanza/S01/Bonanza.S01E01.A.Rose.for.Lotta.1080p.WEB.AVC.EAC3.5.1.mkv"
        );
        assert_eq!(unsorted.unwrap(), "/holsdir/media/Unsorted/file.mkv");
    }

    #[test]
    fn initials() {
        assert_eq!(initial("The Kid"), "K");
        assert_eq!(initial("Die Hard"), "H");
        assert_eq!(initial("2012"), "#");
        assert_eq!(initial("Ägypten"), "Ä");
    }

    #[test]
    fn samples() {
        let roots = [PathBuf::from("/dl/Pkg")];
        assert!(is_sample(Path::new("/dl/Pkg/Sample/x.mkv"), &roots));
        assert!(is_sample(Path::new("/dl/Pkg/movie-sample.mkv"), &roots));
        assert!(!is_sample(
            Path::new("/dl/Pkg/Samples.of.Life.2020.mkv"),
            &roots
        ));
    }
}
