use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use holsdir::engine::{Engine, EngineConfig};
use holsdir_hosters::cnl::testing::encrypt;
use tower::ServiceExt;

async fn setup() -> (Router, Engine) {
    let db = holsdir::db::connect_memory().await;
    let downloads = std::env::temp_dir().join(format!("holsdir-cnl-test-{}", std::process::id()));
    let vault = holsdir::db::vault::Vault::from_key(&[4; 32]);
    let engine = Engine::start(db, Default::default(), EngineConfig::new(downloads, vault))
        .await
        .unwrap();
    (holsdir::api::clicknload::router(engine.clone()), engine)
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, String) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let body = to_bytes(res.into_body(), 1 << 16).await.unwrap();
    (status, String::from_utf8_lossy(&body).into_owned())
}

fn form(uri: &str, fields: &[(&str, &str)]) -> Request<Body> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    Request::post(uri)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body))
        .unwrap()
}

#[tokio::test]
async fn encrypted_links_land_staged() {
    let (app, engine) = setup().await;
    let (crypted, jk) = encrypt(
        b"0123456789abcdef",
        "http://127.0.0.1:1/a.part1.rar\r\nhttp://127.0.0.1:1/a.part2.rar",
    );
    let req = form(
        "/flash/addcrypted2",
        &[
            ("crypted", &crypted),
            ("jk", &jk),
            ("package", "Show S01"),
            ("passwords", "secret\nother"),
        ],
    );
    assert_eq!(
        send(&app, req).await,
        (StatusCode::OK, "success\r\n".into())
    );

    let packages = engine.packages().await.unwrap();
    assert_eq!(packages.len(), 1);
    let p = &packages[0];
    assert_eq!(p.name, "Show S01");
    assert!(p.staged, "click'n'load never starts downloads by itself");
    assert_eq!(p.password.as_deref(), Some("secret"));
    assert_eq!(p.files.len(), 2);
    assert!(
        engine.passwords().await.unwrap().is_empty(),
        "a web page can't fill the saved password list"
    );
}

#[tokio::test]
async fn plain_links_and_bad_keys() {
    let (app, engine) = setup().await;
    let req = form(
        "/flash/add",
        &[("urls", "http://127.0.0.1:1/x.bin\nhttp://127.0.0.1:1/y.bin")],
    );
    assert_eq!(send(&app, req).await.0, StatusCode::OK);
    // No package name: grouped by base name as usual, here one package per file.
    let packages = engine.packages().await.unwrap();
    assert_eq!(packages.iter().map(|p| p.files.len()).sum::<usize>(), 2);
    assert!(packages.iter().all(|p| p.staged));

    let req = form(
        "/flash/addcrypted2",
        &[("crypted", "AAAA"), ("jk", "function f(){}")],
    );
    let (status, body) = send(&app, req).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.starts_with("failed"), "{body}");
}

#[tokio::test]
async fn sites_can_detect_and_reach_it() {
    let (app, _) = setup().await;
    let (status, body) = send(
        &app,
        Request::get("/jdcheck.js").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("jdownloader=true"));

    let preflight = Request::builder()
        .method(Method::OPTIONS)
        .uri("/flash/addcrypted2")
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(preflight).await.unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let h = res.headers();
    assert_eq!(h[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    assert_eq!(h["access-control-allow-private-network"], "true");
}
