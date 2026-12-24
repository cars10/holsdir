//! Plugin tests against a mock server that mimics each service's responses, as documented
//! in their API references and observed by JDownloader/pyLoad. The manual live tests
//! (tests/live.rs) cover the real services.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::{Form, Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use holsdir_hosters::plugins::{Ddownload, OneFichier};
use holsdir_hosters::{Crawler, Credentials, Ctx, HostError, Hoster};
use serde_json::{Value, json};

#[derive(Clone)]
struct Mock {
    base: String,
    dd_unpinned: Arc<AtomicU32>,
    dd_logins: Arc<AtomicU32>,
}

async fn mock() -> (String, Mock) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let state = Mock {
        base: base.clone(),
        dd_unpinned: Arc::default(),
        dd_logins: Arc::default(),
    };
    let app = Router::new()
        // 1fichier
        .route("/1f/check_links.pl", post(of_check))
        .route("/1f/v1/download/get_token.cgi", post(of_token))
        .route("/1f/v1/user/info.cgi", post(of_user))
        .route("/1f/", get(of_page).post(of_post))
        .route("/1f/dir/{id}", get(of_dir))
        // DDownload
        .route("/dd/", get(dd_account).post(dd_root))
        .route("/dd/login", get(dd_login_page))
        .route("/dd/{id}", get(dd_page).post(dd_post))
        .with_state(state.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, state)
}

fn creds(login: &str, secret: &str) -> Credentials {
    Credentials {
        account_id: "1".into(),
        login: login.into(),
        secret: secret.into(),
    }
}

fn bearer(h: &HeaderMap) -> &str {
    h.get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim_start_matches("Bearer ")
}

// ---------- 1fichier ----------

async fn of_check(body: String) -> String {
    let mut out = String::new();
    for part in body.split('&') {
        let url = percent_decode(part.trim_start_matches("links[]="));
        if url.contains("gone") {
            out += &format!("{url};;;NOT FOUND\n");
        } else {
            out += &format!("{url};archive.part1.rar;1048576\n");
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}

async fn of_token(h: HeaderMap, axum::Json(b): axum::Json<Value>) -> axum::Json<Value> {
    axum::Json(match bearer(&h) {
        "key" if b["url"] == "https://1fichier.com/?gone0" => {
            json!({"status": "KO", "message": "Resource not found #469"})
        }
        "key" => json!({"status": "OK", "url": "https://a-1.1fichier.com/p123456"}),
        "free" => json!({"status": "KO", "message": "Must be a customer (Premium, Access) #200"}),
        _ => json!({"status": "KO", "message": "Not authenticated #247"}),
    })
}

async fn of_user() -> axum::Json<Value> {
    axum::Json(
        json!({"status": "OK", "email": "me@x.y", "subscription_end": "2099-01-01 00:00:00"}),
    )
}

/// Free mode like the real site: a cookie, then two forms, then the link.
async fn of_page(State(m): State<Mock>, RawQuery(q): RawQuery) -> Response {
    let id = q
        .unwrap_or_default()
        .split('&')
        .next()
        .unwrap_or("")
        .to_string();
    match id.as_str() {
        "waitid1" => "<div>Warning ! Without premium, you must wait between downloads. You must wait 7 minutes</div>".into_response(),
        "dailyid1" => "<div>You already downloaded for free more than 10 files today.<br/>The free offer is intended to</div>".into_response(),
        "downid1" => (StatusCode::SERVICE_UNAVAILABLE, "<h1>Bad gateway</h1>").into_response(),
        "slotsid1" => "<b>High demand:</b> all free guest slots are currently in use.".into_response(),
        "fastid1" => (
            [(header::SET_COOKIE, "AF=1; path=/")],
            "<script>var ct = 999;</script><form method=\"post\" action=\"\"></form>",
        )
            .into_response(),
        "countid1" => "<script>var ct = 999;</script><form method=\"post\" action=\"\"></form>".into_response(),
        _ => (
            [(header::SET_COOKIE, "AF=1; path=/")],
            format!(
                r#"<script>var ct = 1; $('#dlw').html('Free download in &#x23F3; ' + ct);</script><form method="post" action="{}/1f/?{id}"><input type="hidden" name="adz" value="1.23"><input type="checkbox" name="dl_no_ssl" /><input type="submit" name="save" value="Download"></form><p>Cloud Storage</p>"#,
                m.base
            ),
        )
            .into_response(),
    }
}

async fn of_post(
    State(m): State<Mock>,
    h: HeaderMap,
    RawQuery(q): RawQuery,
    Form(f): Form<HashMap<String, String>>,
) -> Response {
    let cookie = h
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        cookie.contains("LG=en") && cookie.contains("AF=1"),
        "cookies must be kept: {cookie}"
    );
    assert!(!f.contains_key("save") && !f.contains_key("dl_no_ssl"));
    let q = q.unwrap_or_default();
    if q.starts_with("noticeid1") {
        return "<p>Cloud Storage</p><script>var x;</script><p>Come back <b>later</b></p>"
            .into_response();
    }
    if q.starts_with("fastid1") {
        assert_eq!(f.get("did").map(String::as_str), Some("1"));
        return r#"<p>Without Premium, you can only download one file at a time</p><a href="https://a-7.1fichier.com/c9">Click here to download the file</a>"#.into_response();
    }
    let step: u32 = f.get("step").map_or(1, |s| s.parse().unwrap());
    // As many forms as the plugin is willing to submit, or the usual two.
    if step == if q.starts_with("longid1") { 4 } else { 2 } {
        return r#"<a href="https://a-7.1fichier.com/c123/archive.part1.rar" style="x">Click here to download the file</a>"#.into_response();
    }
    if step == 1 {
        assert_eq!(f.get("adz").map(String::as_str), Some("1.23"));
    }
    format!(
        r#"<form method="post" action="{}/1f/?{}"><input type="hidden" name="step" value="{}"><input type="submit" name="save" value="Show the download link"></form>"#,
        m.base,
        q,
        step + 1
    )
    .into_response()
}

async fn of_dir(Path(id): Path<String>) -> axum::Json<Value> {
    assert_eq!(id, "Xk42Pq");
    axum::Json(json!([
        {"link": "https://1fichier.com/?aaaaa11111", "filename": "a.7z.001", "size": 4000},
        {"link": "https://1fichier.com/?bbbbb22222", "filename": "a.7z.002", "size": "4000"}
    ]))
}

#[tokio::test]
async fn onefichier() {
    let (base, _) = mock().await;
    let of = OneFichier::with_base(
        &format!("{base}/1f"),
        &format!("{base}/1f/v1"),
        Duration::ZERO,
    );
    let ctx = Ctx::new();

    assert!(Hoster::matches(&of, "https://1fichier.com/?abcde12345"));
    assert!(Hoster::matches(&of, "https://abcde12345.1fichier.com/"));
    assert!(Hoster::matches(
        &of,
        "https://1fichier.com/?abcde12345&af=123"
    ));
    assert!(!Hoster::matches(&of, "https://1fichier.com/dir/Xk42Pq"));
    assert!(Crawler::matches(&of, "https://1fichier.com/dir/Xk42Pq"));
    assert_eq!(
        of.normalize("https://abcde12345.desfichiers.com/"),
        "https://1fichier.com/?abcde12345"
    );

    let res = of
        .check(
            &ctx,
            &[
                "https://1fichier.com/?aaaaa11111".into(),
                "https://1fichier.com/?gone0".into(),
            ],
        )
        .await;
    let a = res[0].as_ref().unwrap();
    assert_eq!(
        (a.name.as_deref(), a.size, a.online),
        (Some("archive.part1.rar"), Some(1048576), Some(true))
    );
    assert_eq!(res[1].as_ref().unwrap().online, Some(false));

    // Premium via API.
    let link = of
        .resolve(
            &ctx,
            "https://1fichier.com/?aaaaa11111",
            Some(&creds("", "key")),
            None,
        )
        .await
        .unwrap();
    assert_eq!(link.url, "https://a-1.1fichier.com/p123456");
    assert_eq!(
        of.resolve(
            &ctx,
            "https://1fichier.com/?gone0",
            Some(&creds("", "key")),
            None
        )
        .await,
        Err(HostError::Offline)
    );
    assert!(matches!(
        of.resolve(
            &ctx,
            "https://1fichier.com/?x1234",
            Some(&creds("", "free")),
            None
        )
        .await,
        Err(HostError::AuthFailed(_))
    ));
    assert!(
        of.account_info(&ctx, &creds("", "key"))
            .await
            .unwrap()
            .premium
    );

    // The first form goes out without waiting for the countdown, and a link that comes with a
    // notice about the limits is still a link.
    let fast = of
        .resolve(&ctx, "https://1fichier.com/?fastid1", None, None)
        .await
        .unwrap();
    assert_eq!(fast.url, "https://a-7.1fichier.com/c9");
    assert_eq!(ctx.countdown_until.load(Ordering::SeqCst), 0);
    assert!(matches!(
        of.resolve(&ctx, "https://1fichier.com/?slotsid1", None, None)
            .await,
        Err(HostError::HosterDown { secs: 900, .. })
    ));

    // Free mode: page -> countdown -> form -> form -> link, cookies kept; wait notices
    // become IP blocks with the given time. The early form got no link here, so from now on the
    // countdown comes first, and an overlong one becomes a wait.
    let free = of
        .resolve(&ctx, "https://1fichier.com/?aaaaa11111", None, None)
        .await
        .unwrap();
    assert_eq!(
        (free.url.as_str(), free.max_conns),
        ("https://a-7.1fichier.com/c123/archive.part1.rar", 1)
    );
    assert!(
        ctx.countdown_until.load(Ordering::SeqCst) > 0,
        "the countdown is reported"
    );
    assert_eq!(
        of.resolve(&ctx, "https://1fichier.com/?waitid1", None, None)
            .await,
        Err(HostError::IpBlocked { secs: 420 })
    );
    assert_eq!(
        of.resolve(&ctx, "https://1fichier.com/?dailyid1", None, None)
            .await,
        Err(HostError::IpBlocked { secs: 3600 })
    );
    assert!(
        free.headers
            .iter()
            .any(|(k, v)| k == "Cookie" && v.contains("AF=1"))
    );
    assert!(matches!(
        of.resolve(&ctx, "https://1fichier.com/?countid1", None, None)
            .await,
        Err(HostError::Wait { secs: 999, .. })
    ));

    // Unknown pages: quoted in the error without what the first page said already.
    let err = of
        .resolve(&ctx, "https://1fichier.com/?noticeid1", None, None)
        .await
        .unwrap_err();
    let HostError::PluginBroken(msg) = err else {
        panic!("{err:?}")
    };
    assert!(msg.ends_with("(HTTP 200 OK): Come back later"), "{msg}");
    let err = of
        .resolve(&ctx, "https://1fichier.com/?downid1", None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, HostError::Temporary(m) if m.contains("503")),
        "{err:?}"
    );
    // The answer to the last form counts too.
    assert!(
        of.resolve(&ctx, "https://1fichier.com/?longid1", None, None)
            .await
            .is_ok()
    );

    let files = of
        .crawl(&ctx, "https://1fichier.com/dir/Xk42Pq", None)
        .await
        .unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(
        (files[1].name.as_deref(), files[1].size),
        (Some("a.7z.002"), Some(4000))
    );
}

// ---------- DDownload ----------

async fn dd_login_page(State(m): State<Mock>) -> Response {
    m.dd_logins.fetch_add(1, Ordering::SeqCst);
    let form = format!(
        r#"<form method="POST" action="{}/dd/" name="FL"><input type="hidden" name="op" value="login"><input type="hidden" name="token" value="tok42"><input type="hidden" name="rand" value="r1"><input type="text" name="login" value=""><input type="password" name="password"></form>"#,
        m.base
    );
    // Like the real site: the login page assigns a backend; the session will live there only.
    (
        axum::response::AppendHeaders([
            (header::SET_COOKIE, "lang=english; path=/"),
            (header::SET_COOKIE, "srv=b2; Max-Age=2592000"),
        ]),
        form,
    )
        .into_response()
}

async fn dd_root(Form(f): Form<HashMap<String, String>>) -> Response {
    // The real form carries hidden fields that must be sent back.
    if f.get("op").map(String::as_str) == Some("login")
        && f.get("token").map(String::as_str) != Some("tok42")
    {
        return "<b>Session expired, reload the page</b>".into_response();
    }
    match f["op"].as_str() {
        // An account whose session only one of several backends knows (see dd_account).
        "login" if f["password"] == "multi" => {
            ([(header::SET_COOKIE, "xfss=multi; path=/")], "ok").into_response()
        }
        // The password is right, but no backend ever accepts the session.
        "login" if f["password"] == "lost" => {
            ([(header::SET_COOKIE, "xfss=lost; path=/")], "ok").into_response()
        }
        "login" if f["password"] == "pw" => (
            axum::response::AppendHeaders([
                (header::SET_COOKIE, "xfss=sess1; path=/"),
                (header::SET_COOKIE, "login=me; path=/"),
            ]),
            "ok",
        )
            .into_response(),
        "login" => "<b>Incorrect Login or Password</b>".into_response(),
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

fn dd_session(h: &HeaderMap) -> bool {
    h.get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| {
            c.contains("xfss=sess1") || (c.contains("xfss=multi") && c.contains("srv=b2"))
        })
}

/// Like the real site: the file page looks the same with or without a session (details +
/// download form, no logout link); only the form's answer differs.
async fn dd_page(Path(id): Path<String>) -> Response {
    if id == "bbbbbbbbbbbb" {
        return r#"<h1 class="dk-err-title">File Not Found</h1>"#.into_response();
    }
    format!(
        r#"<h2 class="dk-dl-name" title="file.rar">file.rar</h2><p class="dk-dl-size">1.5 GB</p>
        <form name="F1" method="POST" action=""><input type="hidden" name="op" value="download2"><input type="hidden" name="id" value="{id}"><input type="hidden" name="rand" value="r1"><input type="hidden" name="method_premium" value=""></form>"#
    )
    .into_response()
}

async fn dd_post(h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    assert_eq!(f["op"], "download2");
    if !dd_session(&h) {
        // Free users get the countdown + captcha page.
        return r#"<span id="dk2CountdownNum">30</span><div class="cf-turnstile"></div>"#
            .into_response();
    }
    (
        StatusCode::FOUND,
        [(
            header::LOCATION,
            "https://s12.ddownload.com:183/d/token/file.rar",
        )],
    )
        .into_response()
}

/// Several backends: the session lives on the backend the login page assigned (`srv=b2`).
/// Requests pinned to it find the session; unpinned ones land elsewhere (the real site may
/// stay unlucky for many tries in a row).
async fn dd_account(State(m): State<Mock>, h: HeaderMap) -> Response {
    let cookie = h
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if cookie.contains("xfss=multi") {
        m.dd_unpinned.fetch_add(1, Ordering::SeqCst);
        if cookie.contains("srv=b2") {
            return (
                [(header::SET_COOKIE, "srv=b2; Max-Age=2592000")],
                r#"<a href="/?op=logout">Logout</a>"#,
            )
                .into_response();
        }
        return (
            StatusCode::FOUND,
            [
                (header::SET_COOKIE, "srv=b1; Max-Age=2592000"),
                (header::LOCATION, "/login.html"),
            ],
        )
            .into_response();
    }
    if dd_session(&h) {
        // Markup of the live page (2026-11): plan, expiry, traffic ring in MB.
        r#"<a href="/?op=logout">Logout</a>
        <div class="st-row-t st-plan-now"><span class="ma-ultimate-pill">Ultimate</span><small>Active until <b>26 April 2099</b></small></div>
        <span class="st-ring" data-traffic="327775"><svg></svg></span><b>Traffic available</b><span id="trafficValue" hidden>327775</span>"#
            .into_response()
    } else {
        (StatusCode::FOUND, [(header::LOCATION, "/login")]).into_response()
    }
}

#[tokio::test]
async fn ddownload() {
    let (base, m) = mock().await;
    let dd = Ddownload::with_base(&format!("{base}/dd"));
    let ctx = Ctx::new();
    let urls = [
        "https://ddownload.com/aaaaaaaaaaaa/file.rar".to_string(),
        "https://ddl.to/bbbbbbbbbbbb".to_string(),
    ];
    assert!(dd.matches(&urls[0]) && dd.matches(&urls[1]));

    let res = dd.check(&ctx, &urls).await;
    assert_eq!(res[0].as_ref().unwrap().online, Some(true));
    assert_eq!(res[0].as_ref().unwrap().name.as_deref(), Some("file.rar"));
    assert_eq!(res[0].as_ref().unwrap().size, Some(1610612736));
    assert_eq!(res[1].as_ref().unwrap().online, Some(false));

    let c = creds("me", "pw");
    let link = dd.resolve(&ctx, &urls[0], Some(&c), None).await.unwrap();
    assert_eq!(link.url, "https://s12.ddownload.com:183/d/token/file.rar");
    assert_eq!(link.max_conns, 1);
    assert!(
        link.headers
            .iter()
            .any(|(k, v)| k == "Cookie" && v.contains("xfss=sess1"))
    );
    assert_eq!(
        dd.resolve(&ctx, &urls[1], Some(&c), None).await,
        Err(HostError::Offline)
    );
    // Account info from the account page: plan, expiry, traffic ring.
    let info = dd.account_info(&ctx, &c).await.unwrap();
    assert!(info.premium);
    assert_eq!(info.expires_at, Some(4080844800)); // 2099-04-26
    assert_eq!(info.traffic_left, Some(327775 * (1 << 30) / 1000)); // 328 GB
    // The next check reuses the session; changed credentials don't.
    let logins = m.dd_logins.load(Ordering::SeqCst);
    assert!(dd.account_info(&ctx, &c).await.is_ok());
    assert_eq!(m.dd_logins.load(Ordering::SeqCst), logins);
    let bad = creds("me", "bad");
    assert!(matches!(
        dd.account_info(&ctx, &bad).await,
        Err(HostError::AuthFailed(_))
    ));
    assert!(matches!(
        dd.resolve(&ctx, &urls[0], Some(&bad), None).await,
        Err(HostError::AuthFailed(_))
    ));
    assert_eq!(
        dd.resolve(&ctx, &urls[0], None, None).await,
        Err(HostError::CaptchaRequired)
    );

    // Session known only to the backend the login page assigned: pinned from the login on.
    let multi = Credentials {
        account_id: "5".into(),
        ..creds("me", "multi")
    };
    for _ in 0..5 {
        assert!(
            dd.resolve(&ctx, &urls[0], Some(&multi), None).await.is_ok(),
            "pinned backend must keep the session"
        );
    }
}

#[tokio::test]
async fn ddownload_parallel_files_share_one_login() {
    let (base, m) = mock().await;
    let dd = Ddownload::with_base(&format!("{base}/dd"));
    let ctx = Ctx::new();
    let url = "https://ddownload.com/aaaaaaaaaaaa";
    let c = creds("me", "multi");
    let (a, b, d) = tokio::join!(
        dd.resolve(&ctx, url, Some(&c), None),
        dd.resolve(&ctx, url, Some(&c), None),
        dd.resolve(&ctx, url, Some(&c), None),
    );
    assert!(a.is_ok() && b.is_ok() && d.is_ok(), "{a:?} {b:?} {d:?}");
    assert_eq!(m.dd_logins.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn ddownload_rejected_session_is_not_a_wrong_password() {
    let (base, m) = mock().await;
    let dd = Ddownload::with_base(&format!("{base}/dd"));
    let c = creds("me", "lost");
    assert!(matches!(
        dd.account_info(&Ctx::new(), &c).await,
        Err(HostError::AccountUnavailable { .. })
    ));
    assert_eq!(m.dd_logins.load(Ordering::SeqCst), 2, "logs in again once");
}

#[tokio::test]
async fn registry_routes_links() {
    let r = holsdir_hosters::registry();
    let id = |u: &str| r.hoster_for(u).map(|h| h.info().id);
    assert_eq!(id("https://1fichier.com/?abcde12345"), Some("1fichier"));
    assert_eq!(id("https://ddownload.com/abcdefghijkl"), Some("ddownload"));
    // Anything else that is http(s) is a direct download.
    assert_eq!(id("https://example.com/file.zip"), Some("direct"));
    assert_eq!(id("ftp://example.com/file.zip"), None);
    assert!(r.crawler_for("https://1fichier.com/dir/abc").is_some());
}

// ---------- Direct ----------

#[tokio::test]
async fn direct_check() {
    use axum::http::Method;
    use holsdir_hosters::plugins::Direct;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route(
            "/file",
            get(|| async {
                (
                    [(
                        header::CONTENT_DISPOSITION,
                        r#"attachment; filename="real.zip""#,
                    )],
                    vec![0u8; 1234],
                )
            }),
        )
        .route(
            "/moved",
            get(|| async { (StatusCode::FOUND, [(header::LOCATION, "/file")]) }),
        )
        .route("/gone", get(|| async { StatusCode::GONE }))
        // Signed-URL style: HEAD is refused, a ranged GET works.
        .route(
            "/get-only",
            axum::routing::any(|m: Method, h: HeaderMap| async move {
                match (m, h.contains_key(header::RANGE)) {
                    (Method::GET, true) => (
                        StatusCode::PARTIAL_CONTENT,
                        [(header::CONTENT_RANGE, "bytes 0-0/999")],
                        vec![0u8],
                    )
                        .into_response(),
                    _ => StatusCode::FORBIDDEN.into_response(),
                }
            }),
        )
        .route(
            "/broken",
            get(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let urls: Vec<String> = ["file", "moved", "missing", "gone", "get-only", "broken"]
        .iter()
        .map(|p| format!("{base}/{p}"))
        .collect();
    let res = Direct.check(&Ctx::new(), &urls).await;

    let file = res[0].as_ref().unwrap();
    assert_eq!(
        (file.online, file.name.as_deref(), file.size),
        (Some(true), Some("real.zip"), Some(1234))
    );
    assert_eq!(res[1], res[0], "redirects are followed");
    assert_eq!(res[2].as_ref().unwrap().online, Some(false));
    assert_eq!(res[3].as_ref().unwrap().online, Some(false));
    let get_only = res[4].as_ref().unwrap();
    assert_eq!((get_only.online, get_only.size), (Some(true), Some(999)));
    assert!(
        res[5].is_err(),
        "a server error says nothing about the file"
    );
}
