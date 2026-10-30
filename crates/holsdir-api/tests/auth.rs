use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use holsdir_api::AppState;
use holsdir_core::{Config, Toggle};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn app(auth: Toggle) -> (Router, AppState) {
    let db = holsdir_db::connect_memory().await;
    let state = AppState::new(
        db,
        Config {
            auth,
            ..Config::default()
        },
    )
    .await
    .unwrap();
    (holsdir_api::router(state.clone()), state)
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Option<String>, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let cookie = res
        .headers()
        .get(header::SET_COOKIE)
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string());
    let bytes = to_bytes(res.into_body(), 1 << 20).await.unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, cookie, body)
}

fn post(uri: &str, body: Value) -> Request<Body> {
    Request::post(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn setup_session_and_tokens() {
    let (app, state) = app(Toggle::Enabled).await;
    let setup_token = state.setup_token.lock().unwrap().clone().unwrap();

    // Protected routes reject anonymous callers.
    let (s, _, _) = send(
        &app,
        Request::get("/api/v1/system").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // Setup rejects a wrong token and a short password.
    let (s, _, _) = send(
        &app,
        post(
            "/api/v1/auth/setup",
            json!({"setup_token": "x", "password": "longenough"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _) = send(
        &app,
        post(
            "/api/v1/auth/setup",
            json!({"setup_token": setup_token, "password": "short"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, cookie, _) = send(
        &app,
        post(
            "/api/v1/auth/setup",
            json!({"setup_token": setup_token, "password": "correct horse"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let cookie = cookie.unwrap();

    // Setup only works once.
    let (s, _, _) = send(
        &app,
        post(
            "/api/v1/auth/setup",
            json!({"setup_token": setup_token, "password": "correct horse"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);

    // Session cookie works for reads.
    let (s, _, body) = send(
        &app,
        Request::get("/api/v1/system")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body["auth_enabled"], true);

    // Cookie writes need the CSRF header.
    let mut req = post("/api/v1/tokens", json!({"name": "script"}));
    req.headers_mut()
        .insert(header::COOKIE, cookie.parse().unwrap());
    let (s, _, _) = send(&app, req).await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    let mut req = post("/api/v1/tokens", json!({"name": "script"}));
    req.headers_mut()
        .insert(header::COOKIE, cookie.parse().unwrap());
    req.headers_mut()
        .insert("x-holsdir-csrf", "1".parse().unwrap());
    let (s, _, body) = send(&app, req).await;
    assert_eq!(s, StatusCode::CREATED);
    let token = body["token"].as_str().unwrap().to_string();
    let id = body["id"].as_i64().unwrap();

    // Bearer token works without cookie or CSRF header, also for writes.
    let bearer = format!("Bearer {token}");
    let (s, _, _) = send(
        &app,
        Request::get("/api/v1/system")
            .header(header::AUTHORIZATION, &bearer)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = send(
        &app,
        Request::delete(format!("/api/v1/tokens/{id}"))
            .header(header::AUTHORIZATION, &bearer)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    // A revoked token stops working.
    let (s, _, _) = send(
        &app,
        Request::get("/api/v1/system")
            .header(header::AUTHORIZATION, &bearer)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // Login with the wrong password fails; with the right one succeeds.
    let (s, _, _) = send(
        &app,
        post("/api/v1/auth/login", json!({"password": "wrong password"})),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, new_cookie, _) = send(
        &app,
        post("/api/v1/auth/login", json!({"password": "correct horse"})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let new_cookie = new_cookie.unwrap();

    // Logout ends that session.
    let mut req = post("/api/v1/auth/logout", json!({}));
    req.headers_mut()
        .insert(header::COOKIE, new_cookie.parse().unwrap());
    send(&app, req).await;
    let (s, _, _) = send(
        &app,
        Request::get("/api/v1/system")
            .header(header::COOKIE, &new_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn auth_disabled_allows_everything() {
    let (app, state) = app(Toggle::Disabled).await;
    assert!(state.setup_token.lock().unwrap().is_none());
    let (s, _, body) = send(
        &app,
        Request::get("/api/v1/system").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body["auth_enabled"], false);
}

#[tokio::test]
async fn openapi_lists_all_routes() {
    let paths: Vec<String> = holsdir_api::openapi().paths.paths.into_keys().collect();
    for p in [
        "/api/v1/auth/login",
        "/api/v1/system",
        "/api/v1/tokens",
        "/api/v1/tokens/{id}",
    ] {
        assert!(paths.iter().any(|x| x == p), "missing {p} in {paths:?}");
    }
}
