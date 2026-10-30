//! Plugin tests against a mock server that mimics each service's responses, as documented
//! in their API references and observed by JDownloader/pyLoad. The nightly live canary
//! (tests/live.rs) covers the real services.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::{Form, Path, Query, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use holsdir_hosters::plugins::{Ddownload, Nitroflare, OneFichier, Rapidgator, RealDebrid};
use holsdir_hosters::{Crawler, Credentials, Ctx, Debrid, HostError, Hoster};
use serde_json::{Value, json};

#[derive(Clone)]
struct Mock {
    base: String,
    rg_logins: Arc<AtomicU32>,
}

async fn mock() -> (String, Mock) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let state = Mock {
        base: base.clone(),
        rg_logins: Arc::default(),
    };
    let app = Router::new()
        // Real-Debrid
        .route("/rd/user", get(rd_user))
        .route(
            "/rd/hosts/domains",
            get(|| async { axum::Json(json!(["rapidgator.net", "1fichier.com"])) }),
        )
        .route("/rd/unrestrict/link", post(rd_unrestrict))
        // Rapidgator
        .route("/rg/api/v2/user/login", get(rg_login))
        .route("/rg/api/v2/file/{method}", get(rg_file))
        .route("/rg/file/{id}", get(rg_page))
        // 1fichier
        .route("/1f/check_links.pl", post(of_check))
        .route("/1f/v1/download/get_token.cgi", post(of_token))
        .route("/1f/v1/user/info.cgi", post(of_user))
        .route("/1f/", get(of_page).post(of_post))
        .route("/1f/dir/{id}", get(of_dir))
        // NitroFlare
        .route("/nf/{method}", get(nf_api))
        // DDownload
        .route("/dd/", post(dd_root))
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

// ---------- Real-Debrid ----------

async fn rd_user(h: HeaderMap) -> Response {
    if bearer(&h) != "good" {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({"error": "bad_token", "error_code": 8})),
        )
            .into_response();
    }
    axum::Json(json!({"id": 1, "username": "u", "type": "premium", "premium": 86400, "expiration": "2027-01-01T00:00:00.000Z"}))
        .into_response()
}

async fn rd_unrestrict(h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    if bearer(&h) != "good" {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({"error": "bad_token", "error_code": 8})),
        )
            .into_response();
    }
    match f["link"].as_str() {
        l if l.contains("offline") => (StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({"error": "unavailable_file", "error_code": 24}))).into_response(),
        l if l.contains("quota") => (StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({"error": "traffic_exhausted", "error_code": 23}))).into_response(),
        _ => axum::Json(json!({"id": "X", "filename": "a.rar", "filesize": 1000, "download": "https://dl.rd/x/a.rar", "chunks": 16})).into_response(),
    }
}

#[tokio::test]
async fn realdebrid() {
    let (base, _) = mock().await;
    let rd = RealDebrid::with_base(&format!("{base}/rd"));
    let ctx = Ctx::new();
    let good = creds("", "good");

    let info = rd.account_info(&ctx, &good).await.unwrap();
    assert!(info.premium && info.expires_at.is_some());
    assert!(matches!(
        rd.account_info(&ctx, &creds("", "bad")).await,
        Err(HostError::AuthFailed(_))
    ));
    assert_eq!(
        rd.supported_domains(&ctx, &good).await.unwrap(),
        ["rapidgator.net", "1fichier.com"]
    );

    let link = rd
        .resolve(&ctx, "https://rapidgator.net/file/abc", &good, None)
        .await
        .unwrap();
    assert_eq!(
        (link.url.as_str(), link.max_conns, link.size),
        ("https://dl.rd/x/a.rar", 16, Some(1000))
    );
    assert_eq!(
        rd.resolve(&ctx, "https://h/offline", &good, None).await,
        Err(HostError::Offline)
    );
    assert_eq!(
        rd.resolve(&ctx, "https://h/quota", &good, None).await,
        Err(HostError::QuotaExceeded)
    );
}

// ---------- Rapidgator ----------

async fn rg_login(State(m): State<Mock>, Query(q): Query<HashMap<String, String>>) -> Response {
    if q.get("password").map(String::as_str) != Some("pw") {
        return axum::Json(json!({"response": null, "status": 401, "details": "Error: Login or password is wrong"})).into_response();
    }
    let n = m.rg_logins.fetch_add(1, Ordering::SeqCst);
    axum::Json(json!({"response": {"token": format!("tok{n}"), "user": {"is_premium": true, "premium_end_time": 1900000000, "traffic": {"total": null, "left": 5000}}}, "status": 200, "details": null}))
        .into_response()
}

async fn rg_file(Path(method): Path<String>, Query(q): Query<HashMap<String, String>>) -> Response {
    // tok0 is treated as expired to exercise the re-login path.
    if q["token"] == "tok0" {
        return axum::Json(
            json!({"response": null, "status": 401, "details": "Error: Session doesn't exist"}),
        )
        .into_response();
    }
    if q["file_id"] == "gone" {
        return axum::Json(
            json!({"response": null, "status": 404, "details": "Error: File not found"}),
        )
        .into_response();
    }
    match method.as_str() {
        "info" => axum::Json(json!({"response": {"file": {"name": "movie.mkv", "size": 50000000, "hash": "abc"}}, "status": 200, "details": null})),
        _ => axum::Json(json!({"response": {"download_url": "http://pr3.rapidgator.net/?r=download&s=1", "delay": 0}, "status": 200, "details": null})),
    }
    .into_response()
}

async fn rg_page(Path(id): Path<String>) -> Response {
    if id == "gone" {
        return (StatusCode::NOT_FOUND, "404 File not found").into_response();
    }
    "<html><title>Download file movie.mkv</title><div>File size: <strong>47.68 MB</strong></div></html>".into_response()
}

#[tokio::test]
async fn rapidgator() {
    let (base, m) = mock().await;
    let rg = Rapidgator::with_base(&format!("{base}/rg"));
    let ctx = Ctx::new();
    let c = creds("me@x.y", "pw");

    assert!(rg.matches("https://rapidgator.net/file/abc123/movie.mkv.html"));
    assert!(rg.matches("https://rg.to/file/abc123"));
    assert!(!rg.matches("https://rapidgator.net/folder/1/x.html"));
    assert_eq!(
        rg.normalize("https://rg.to/file/ABC123/x"),
        "https://rapidgator.net/file/abc123"
    );

    // The first token (tok0) is "expired": the plugin must log in again and retry.
    let link = rg
        .resolve(&ctx, "https://rapidgator.net/file/abc123", Some(&c), None)
        .await
        .unwrap();
    assert_eq!(link.url, "https://pr3.rapidgator.net/?r=download&s=1");
    assert_eq!(
        (link.name.as_deref(), link.size, link.max_conns),
        (Some("movie.mkv"), Some(50000000), 5)
    );
    assert_eq!(m.rg_logins.load(Ordering::SeqCst), 2);

    assert_eq!(
        rg.resolve(&ctx, "https://rapidgator.net/file/gone", Some(&c), None)
            .await,
        Err(HostError::Offline)
    );
    assert_eq!(
        rg.resolve(&ctx, "https://rapidgator.net/file/abc", None, None)
            .await,
        Err(HostError::CaptchaRequired)
    );
    assert!(matches!(
        rg.account_info(&ctx, &creds("me@x.y", "nope")).await,
        Err(HostError::AuthFailed(_))
    ));
    let info = rg.account_info(&ctx, &c).await.unwrap();
    assert_eq!((info.premium, info.traffic_left), (true, Some(5000)));

    let checked = rg
        .check(
            &ctx,
            &[
                "https://rapidgator.net/file/abc".into(),
                "https://rapidgator.net/file/gone".into(),
            ],
        )
        .await;
    let ok = checked[0].as_ref().unwrap();
    assert_eq!(
        (ok.name.as_deref(), ok.online),
        (Some("movie.mkv"), Some(true))
    );
    assert!(ok.size.unwrap() > 49_000_000);
    assert_eq!(checked[1].as_ref().unwrap().online, Some(false));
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

async fn of_page(State(m): State<Mock>, RawQuery(q): RawQuery) -> Response {
    let id = q
        .unwrap_or_default()
        .split('&')
        .next()
        .unwrap_or("")
        .to_string();
    match id.as_str() {
        "waitid1" => "<div>Warning ! Without premium, you must wait between downloads. You must wait 7 minutes</div>".into_response(),
        _ => format!(
            r#"<form method="post" action="{}/1f/?{id}"><input type="hidden" name="adz" value="1.23"><input type="submit" name="save" value="Download"></form>"#,
            m.base
        )
        .into_response(),
    }
}

async fn of_post(Form(f): Form<HashMap<String, String>>) -> Response {
    assert_eq!(f.get("adz").map(String::as_str), Some("1.23"));
    assert!(!f.contains_key("save"));
    r#"<a href="https://a-7.1fichier.com/c123/archive.part1.rar" style="x">Click here to download the file</a>"#.into_response()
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

    // Free mode: page -> form -> link; wait notices become IP blocks with the given time.
    let free = of
        .resolve(&ctx, "https://1fichier.com/?aaaaa11111", None, None)
        .await
        .unwrap();
    assert_eq!(
        (free.url.as_str(), free.max_conns),
        ("https://a-7.1fichier.com/c123/archive.part1.rar", 1)
    );
    assert_eq!(
        of.resolve(&ctx, "https://1fichier.com/?waitid1", None, None)
            .await,
        Err(HostError::IpBlocked { secs: 420 })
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

// ---------- NitroFlare ----------

async fn nf_api(
    Path(method): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> axum::Json<Value> {
    axum::Json(match method.as_str() {
        "getFileInfo" => json!({"type": "success", "result": {"files": {
            "AAA111": {"status": "online", "name": "x.rar", "size": "2048", "url": "https://nitroflare.com/view/AAA111/x.rar"},
            "BBB222": {"status": "offline"}
        }}}),
        "getKeyInfo" if q["premiumKey"] == "key" => {
            json!({"type": "success", "result": {"status": "active", "expiryDate": "2099-01-01 00:00:00", "trafficLeft": 1000}})
        }
        "getKeyInfo" => json!({"type": "error", "message": "Wrong login", "code": 8}),
        "getDownloadLink" if q["premiumKey"] == "captcha" => {
            json!({"type": "error", "message": "Captcha required", "code": 12})
        }
        "getDownloadLink" if q["file"] == "BBB222" => {
            json!({"type": "error", "message": "File doesn't exist", "code": 4})
        }
        "getDownloadLink" => {
            json!({"type": "success", "result": {"url": "https://s1.nitroflare.com/d/x.rar", "name": "x.rar", "size": "2048"}})
        }
        _ => json!({"type": "error", "message": "?", "code": 99}),
    })
}

#[tokio::test]
async fn nitroflare() {
    let (base, _) = mock().await;
    let nf = Nitroflare::with_base(&format!("{base}/nf"));
    let ctx = Ctx::new();
    let urls = [
        "https://nitroflare.com/view/AAA111/x.rar".to_string(),
        "https://nitro.download/view/BBB222".to_string(),
    ];
    let res = nf.check(&ctx, &urls).await;
    assert_eq!(res[0].as_ref().unwrap().size, Some(2048));
    assert_eq!(res[1].as_ref().unwrap().online, Some(false));

    let c = creds("me", "key");
    assert_eq!(
        nf.resolve(&ctx, &urls[0], Some(&c), None)
            .await
            .unwrap()
            .url,
        "https://s1.nitroflare.com/d/x.rar"
    );
    assert_eq!(
        nf.resolve(&ctx, &urls[1], Some(&c), None).await,
        Err(HostError::Offline)
    );
    assert!(matches!(
        nf.resolve(&ctx, &urls[0], Some(&creds("me", "captcha")), None)
            .await,
        Err(HostError::AccountUnavailable { .. })
    ));
    assert!(matches!(
        nf.account_info(&ctx, &creds("me", "bad")).await,
        Err(HostError::AuthFailed(_))
    ));
    assert_eq!(
        nf.account_info(&ctx, &c).await.unwrap().traffic_left,
        Some(1000)
    );
}

// ---------- DDownload ----------

async fn dd_root(Form(f): Form<HashMap<String, String>>) -> Response {
    match f["op"].as_str() {
        "login" if f["password"] == "pw" => {
            (axum::response::AppendHeaders([(header::SET_COOKIE, "xfss=sess1; path=/"), (header::SET_COOKIE, "login=me; path=/")]), "ok").into_response()
        }
        "login" => "<b>Incorrect Login or Password</b>".into_response(),
        "checkfiles" => r#"<table><tr><td>https://ddownload.com/aaaaaaaaaaaa</td><td style="color:green">Found</td><td>1.5 GB</td></tr>
            <tr><td>https://ddownload.com/bbbbbbbbbbbb</td><td style="color:red">Not found!</td><td></td></tr></table>"#.into_response(),
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

async fn dd_page(Path(id): Path<String>, h: HeaderMap) -> Response {
    let cookie = h
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !cookie.contains("xfss=sess1") {
        return r#"<form><input name="op" value="login"><input name="password"></form>"#
            .into_response();
    }
    if id == "bbbbbbbbbbbb" {
        return "<h2>File Not Found</h2>".into_response();
    }
    format!(r#"<form method="POST"><input type="hidden" name="op" value="download2"><input type="hidden" name="id" value="{id}"><input name="rand" value="r1"></form>"#).into_response()
}

async fn dd_post(Form(f): Form<HashMap<String, String>>) -> Response {
    assert_eq!(f["op"], "download2");
    (
        StatusCode::FOUND,
        [(
            header::LOCATION,
            "https://s12.ddownload.com:183/d/token/file.rar",
        )],
    )
        .into_response()
}

#[tokio::test]
async fn ddownload() {
    let (base, _) = mock().await;
    let dd = Ddownload::with_base(&format!("{base}/dd"));
    let ctx = Ctx::new();
    let urls = [
        "https://ddownload.com/aaaaaaaaaaaa/file.rar".to_string(),
        "https://ddl.to/bbbbbbbbbbbb".to_string(),
    ];
    assert!(dd.matches(&urls[0]) && dd.matches(&urls[1]));

    let res = dd.check(&ctx, &urls).await;
    assert_eq!(res[0].as_ref().unwrap().online, Some(true));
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
    let bad = Credentials {
        account_id: "2".into(),
        ..creds("me", "bad")
    };
    assert!(matches!(
        dd.resolve(&ctx, &urls[0], Some(&bad), None).await,
        Err(HostError::AuthFailed(_))
    ));
    assert_eq!(
        dd.resolve(&ctx, &urls[0], None, None).await,
        Err(HostError::CaptchaRequired)
    );
}

#[tokio::test]
async fn registry_routes_links() {
    let r = holsdir_hosters::registry(false);
    let id = |u: &str| r.hoster_for(u).map(|h| h.info().id);
    assert_eq!(id("https://rapidgator.net/file/abc"), Some("rapidgator"));
    assert_eq!(id("https://1fichier.com/?abcde12345"), Some("1fichier"));
    assert_eq!(id("https://nitroflare.com/view/ABC"), Some("nitroflare"));
    assert_eq!(id("https://ddownload.com/abcdefghijkl"), Some("ddownload"));
    assert_eq!(id("https://example.com/file.zip"), None);
    assert!(r.crawler_for("https://1fichier.com/dir/abc").is_some());
    assert_eq!(
        holsdir_hosters::registry(true)
            .hoster_for("https://example.com/f.zip")
            .map(|h| h.info().id),
        Some("direct")
    );
    assert!(r.debrid("realdebrid").is_some());
}
