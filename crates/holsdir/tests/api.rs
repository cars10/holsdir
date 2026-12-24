use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use holsdir::api::AppState;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn app() -> (Router, AppState) {
    let db = holsdir::db::connect_memory().await;
    let downloads = std::env::temp_dir().join(format!("holsdir-api-test-{}", std::process::id()));
    let vault = holsdir::db::vault::Vault::from_key(&[3; 32]);
    let engine_cfg = holsdir::engine::EngineConfig::new(downloads, vault);
    let engine = holsdir::engine::Engine::start(db.clone(), Default::default(), engine_cfg)
        .await
        .unwrap();
    let state = AppState::new(db, clap::Parser::parse_from(["holsdir"]), engine)
        .await
        .unwrap();
    (holsdir::api::router(state.clone()), state)
}

/// An app whose admin is set up, with every request sent as that logged-in session.
async fn logged_in_app() -> Router {
    let (app, state) = app().await;
    let setup_token = state.setup_token.lock().unwrap().clone().unwrap();
    let (s, cookie, _) = send(
        &app,
        post(
            "/api/v1/auth/setup",
            json!({"setup_token": setup_token, "password": "correct horse"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let cookie = header::HeaderValue::from_str(&cookie.unwrap()).unwrap();
    app.layer(tower::util::MapRequestLayer::new(
        move |mut req: Request<Body>| {
            let h = req.headers_mut();
            h.insert(header::COOKIE, cookie.clone());
            h.insert(
                holsdir::api::auth::CSRF_HEADER,
                header::HeaderValue::from_static("1"),
            );
            req
        },
    ))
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
    let (app, state) = app().await;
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
    let (s, _, _) = send(
        &app,
        Request::get("/api/v1/system")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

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
    let id = body["id"].as_str().unwrap().to_string();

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

    // Settings hold hooks (shell commands): a token can't read or change them, a session can.
    let hooks = json!({"hooks": [{"event": "*", "command": "id", "enabled": true}]});
    let mut req = json_req("PATCH", "/api/v1/settings", hooks.clone());
    req.headers_mut()
        .insert(header::AUTHORIZATION, bearer.parse().unwrap());
    let (s, _, body) = send(&app, req).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{body}");
    let (s, _, _) = send(
        &app,
        Request::get("/api/v1/settings")
            .header(header::AUTHORIZATION, &bearer)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let mut req = json_req("PATCH", "/api/v1/settings", hooks);
    req.headers_mut()
        .insert(header::COOKIE, cookie.parse().unwrap());
    req.headers_mut()
        .insert("x-holsdir-csrf", "1".parse().unwrap());
    let (s, _, body) = send(&app, req).await;
    assert_eq!(s, StatusCode::OK, "{body}");

    // Nor can a token manage tokens, read logs (hook commands and output) or touch sessions.
    let revoke = format!("/api/v1/tokens/{id}");
    for (method, uri) in [
        ("GET", "/api/v1/tokens"),
        ("POST", "/api/v1/tokens"),
        ("DELETE", &revoke),
        ("GET", "/api/v1/log"),
        ("GET", &format!("/api/v1/packages/{id}/log")),
        ("PUT", "/api/v1/auth/password"),
        ("POST", "/api/v1/auth/logout-all"),
    ] {
        let mut req = json_req(method, uri, json!({"name": "backdoor"}));
        req.headers_mut()
            .insert(header::AUTHORIZATION, bearer.parse().unwrap());
        let (s, _, _) = send(&app, req).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{method} {uri}");
    }

    let (s, _, _) = send(
        &app,
        Request::delete(&revoke)
            .header(header::COOKIE, &cookie)
            .header("x-holsdir-csrf", "1")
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
async fn change_password_and_logout_everywhere() {
    let (app, state) = app().await;
    let setup_token = state.setup_token.lock().unwrap().clone().unwrap();
    let setup = json!({"setup_token": setup_token, "password": "correct horse"});
    let (_, first, _) = send(&app, post("/api/v1/auth/setup", setup)).await;
    let login = |pw: &str| post("/api/v1/auth/login", json!({ "password": pw }));
    let (_, other, _) = send(&app, login("correct horse")).await;
    let (first, other) = (first.unwrap(), other.unwrap());

    let with = |cookie: &str, mut req: Request<Body>| {
        let h = req.headers_mut();
        h.insert(header::COOKIE, cookie.parse().unwrap());
        h.insert("x-holsdir-csrf", "1".parse().unwrap());
        req
    };
    let change = |current: &str, new: &str| {
        let body = json!({"current_password": current, "new_password": new});
        json_req("PUT", "/api/v1/auth/password", body)
    };
    let system = || Request::get("/api/v1/system").body(Body::empty()).unwrap();

    let (s, _, _) = send(&app, change("correct horse", "battery staple")).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    for (current, new) in [("wrong", "battery staple"), ("correct horse", "short")] {
        let (s, _, _) = send(&app, with(&first, change(current, new))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }
    let mut access = state.access_changed.subscribe();
    let req = with(&first, change("correct horse", "battery staple"));
    let (s, fresh, _) = send(&app, req).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let fresh = fresh.unwrap();
    assert!(access.has_changed().unwrap(), "open WebSockets close");
    access.mark_unchanged();

    // Only the session that changed it goes on, with its new cookie.
    for (cookie, want) in [
        (&first, StatusCode::UNAUTHORIZED),
        (&other, StatusCode::UNAUTHORIZED),
        (&fresh, StatusCode::OK),
    ] {
        assert_eq!(send(&app, with(cookie, system())).await.0, want);
    }
    let (s, _, _) = send(&app, login("correct horse")).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, again, _) = send(&app, login("battery staple")).await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    let req = with(&fresh, post("/api/v1/auth/logout-all", json!({})));
    assert_eq!(send(&app, req).await.0, StatusCode::NO_CONTENT);
    assert!(access.has_changed().unwrap());
    for cookie in [fresh, again.unwrap()] {
        let (s, _, _) = send(&app, with(&cookie, system())).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn wrong_passwords_slow_down_guessing() {
    let (app, state) = app().await;
    let setup_token = state.setup_token.lock().unwrap().clone().unwrap();
    let setup = json!({"setup_token": setup_token, "password": "correct horse"});
    send(&app, post("/api/v1/auth/setup", setup)).await;
    let guess = || post("/api/v1/auth/login", json!({"password": "wrong"}));

    let start = std::time::Instant::now();
    // The first client hangs up right away: its wrong password still blocks the next check.
    let hung_up = tokio::time::timeout(std::time::Duration::from_millis(5), send(&app, guess()));
    assert!(hung_up.await.is_err(), "answered before it could hang up");
    let filter = holsdir::db::log::Filter {
        limit: 10,
        ..Default::default()
    };
    // Logged once the password was checked; the pause comes after it.
    while !(state.engine.log(&filter).await.unwrap().iter())
        .any(|l| l.message == "wrong admin password")
    {
        assert!(start.elapsed() < std::time::Duration::from_secs(20));
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(state.password_check.available_permits(), 0);
    let (a, b) = tokio::join!(send(&app, guess()), send(&app, guess()));
    assert_eq!(
        (a.0, b.0),
        (StatusCode::UNAUTHORIZED, StatusCode::UNAUTHORIZED)
    );
    assert!(start.elapsed() >= std::time::Duration::from_secs(2));
}

/// Routes and their documentation are registered together, so the spec knows every route.
#[tokio::test]
async fn only_the_login_routes_are_public() {
    let (app, _) = app().await;
    let mut public = Vec::new();
    for (path, item) in holsdir::api::openapi().paths.paths {
        let uri = path.replace("{id}", "00000000-0000-7000-8000-000000000000");
        assert!(!uri.contains('{'), "fill in the parameter of {path}");
        for (method, op) in [
            ("GET", item.get),
            ("POST", item.post),
            ("PUT", item.put),
            ("PATCH", item.patch),
            ("DELETE", item.delete),
        ] {
            if op.is_none() {
                continue;
            }
            let req = json_req(method, &uri, json!({}));
            if send(&app, req).await.0 != StatusCode::UNAUTHORIZED {
                public.push(format!("{method} {path}"));
            }
        }
    }
    public.sort();
    assert_eq!(
        public,
        [
            "GET /api/v1/auth/status",
            "POST /api/v1/auth/login",
            "POST /api/v1/auth/logout",
            "POST /api/v1/auth/setup",
        ]
    );
}

#[tokio::test]
async fn docs_are_served_locally() {
    let (app, _) = app().await;
    let get = |uri: &str| Request::get(uri).body(Body::empty()).unwrap();
    let (s, _, spec) = send(&app, get("/api/openapi.json")).await;
    assert_eq!(
        (s, &spec["info"]["title"]),
        (StatusCode::OK, &json!("holsdir"))
    );
    let uri = "/api/docs/swagger-initializer.js";
    let res = app.clone().oneshot(get(uri)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let js = to_bytes(res.into_body(), 1 << 20).await.unwrap();
    let js = String::from_utf8_lossy(&js);
    assert!(js.contains(r#""url": "/api/openapi.json""#), "{js}");
    assert!(js.contains(r#""validatorUrl": "none""#), "{js}");
}

fn json_req(method: &str, uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn packages_and_settings() {
    let app = logged_in_app().await;

    // Links without a plugin are rejected, not added.
    let (s, _, body) = send(
        &app,
        json_req("POST", "/api/v1/packages", json!({"urls": ["ftp://x/y"]})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{body}");
    assert_eq!(body["packages"].as_array().unwrap().len(), 0);
    assert_eq!(body["rejected"].as_array().unwrap().len(), 1);

    // Plain http links need no plugin: pasted text becomes a staged package.
    // Port 9 (discard) refuses connections, so the file just retries in the background.
    let text =
        "part 1: http://127.0.0.1:9/a/Show.part1.rar\npart 2: http://127.0.0.1:9/a/Show.part2.rar";
    let (s, _, body) = send(
        &app,
        json_req("POST", "/api/v1/packages", json!({"text": text})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{body}");
    let pkg = &body["packages"][0];
    assert_eq!(pkg["name"], "Show");
    assert_eq!(pkg["staged"], true);
    assert_eq!(pkg["files"].as_array().unwrap().len(), 2);
    let id = pkg["id"].as_str().unwrap().to_string();

    // Ids are UUIDs; anything else is rejected before reaching the handler.
    assert!(uuid::Uuid::parse_str(&id).is_ok());
    let (s, _, _) = send(
        &app,
        Request::get("/api/v1/packages/42")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let confirm = || {
        Request::post(format!("/api/v1/packages/{id}/confirm"))
            .body(Body::empty())
            .unwrap()
    };
    assert_eq!(send(&app, confirm()).await.0, StatusCode::NO_CONTENT);
    assert_eq!(send(&app, confirm()).await.0, StatusCode::BAD_REQUEST);

    let (s, _, body) = send(
        &app,
        json_req(
            "PATCH",
            &format!("/api/v1/packages/{id}"),
            json!({"priority": 3}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body["priority"], 3);

    let (s, _, _) = send(
        &app,
        Request::post(format!("/api/v1/packages/{id}/pause"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, _, body) = send(
        &app,
        Request::get(format!("/api/v1/packages/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(
        body["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["status"] == "paused"),
        "{body}"
    );

    let (s, _, _) = send(
        &app,
        Request::delete(format!("/api/v1/packages/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _, _) = send(
        &app,
        Request::get(format!("/api/v1/packages/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (s, _, _) = send(
        &app,
        json_req("PATCH", "/api/v1/settings", json!({"bogus": 1})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _) = send(
        &app,
        json_req(
            "PATCH",
            "/api/v1/settings",
            json!({"max_parallel_downloads": 0}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, body) = send(
        &app,
        json_req(
            "PATCH",
            "/api/v1/settings",
            json!({"speed_limit_kib": 1024}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body["speed_limit_kib"], 1024);
    assert_eq!(body["max_parallel_downloads"], 3);
}

#[tokio::test]
async fn services_and_account_validation() {
    let app = logged_in_app().await;
    let (s, _, body) = send(
        &app,
        Request::get("/api/v1/services")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let ids: Vec<&str> = body
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["1fichier", "ddownload"]);

    let (s, _, _) = send(
        &app,
        json_req(
            "POST",
            "/api/v1/accounts",
            json!({"service": "nope", "secret": "x"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, body) = send(
        &app,
        json_req(
            "POST",
            "/api/v1/accounts",
            json!({"service": "1fichier", "secret": " "}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "API key is required");
    let (s, _, body) = send(
        &app,
        json_req(
            "POST",
            "/api/v1/accounts",
            json!({"service": "ddownload", "secret": "pw"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "Username is required");
}

// ---------- WebSocket ----------

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Serves the app on a real port, with one logged-in session (its cookie is returned).
async fn serve() -> (std::net::SocketAddr, AppState, String) {
    let (app, state) = app().await;
    let hash = holsdir::api::auth::sha256_hex("s3ss10n");
    holsdir::db::auth::create_session(&state.db, &hash, 60)
        .await
        .unwrap();
    let cookie = format!("{}=s3ss10n", holsdir::api::auth::SESSION_COOKIE);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (addr, state, cookie)
}

/// Connects with these headers; the error is the status it was refused with.
async fn connect(
    addr: std::net::SocketAddr,
    headers: &[(&'static str, &str)],
) -> Result<Socket, StatusCode> {
    use tokio_tungstenite::tungstenite::{Error, client::IntoClientRequest};
    let mut req = format!("ws://{addr}/api/v1/ws")
        .into_client_request()
        .unwrap();
    for (k, v) in headers {
        req.headers_mut().insert(*k, v.parse().unwrap());
    }
    match tokio_tungstenite::connect_async(req).await {
        Ok((socket, _)) => Ok(socket),
        Err(Error::Http(res)) => Err(res.status()),
        Err(e) => panic!("{e}"),
    }
}

/// The next event, `None` once the server closed the connection.
async fn next_event(socket: &mut Socket) -> Option<Value> {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    let next = tokio::time::timeout(std::time::Duration::from_secs(10), socket.next());
    match next.await.expect("nothing arrived") {
        Some(Ok(Message::Text(t))) => Some(serde_json::from_str(&t).unwrap()),
        Some(Ok(Message::Close(_))) | None => None,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn websocket_sends_a_snapshot_then_events() {
    use holsdir::engine::Intake;
    let (addr, state, cookie) = serve().await;
    let intake = |name: &str| Intake {
        urls: vec![format!("http://127.0.0.1:9/{name}.bin")],
        autostart: Some(false),
        ..Default::default()
    };
    state.engine.add_links(intake("before")).await.unwrap();

    let mut socket = connect(addr, &[("cookie", &cookie)]).await.unwrap();
    let snapshot = next_event(&mut socket).await.unwrap();
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(snapshot["packages"][0]["name"], "before");

    state.engine.add_links(intake("after")).await.unwrap();
    loop {
        let ev = next_event(&mut socket).await.expect("closed");
        if ev["type"] == "package" && ev["package"]["name"] == "after" {
            break;
        }
    }
}

/// Browsers send the session cookie along from any site, so the origin has to match.
#[tokio::test]
async fn websocket_refuses_strangers_and_other_sites() {
    let (addr, _, cookie) = serve().await;
    assert_eq!(
        connect(addr, &[]).await.err(),
        Some(StatusCode::UNAUTHORIZED)
    );
    for origin in ["https://evil.example", "null"] {
        let headers = [("cookie", cookie.as_str()), ("origin", origin)];
        let refused = connect(addr, &headers).await.err();
        assert_eq!(refused, Some(StatusCode::FORBIDDEN), "{origin}");
    }
    let own = format!("http://{addr}");
    let headers = [("cookie", cookie.as_str()), ("origin", &own)];
    assert!(connect(addr, &headers).await.is_ok());
}

#[tokio::test]
async fn websocket_closes_when_access_is_revoked() {
    let (addr, state, cookie) = serve().await;
    let mut socket = connect(addr, &[("cookie", &cookie)]).await.unwrap();
    assert_eq!(next_event(&mut socket).await.unwrap()["type"], "snapshot");

    let mut req = post("/api/v1/auth/logout-all", json!({}));
    req.headers_mut()
        .insert(header::COOKIE, cookie.parse().unwrap());
    req.headers_mut()
        .insert("x-holsdir-csrf", "1".parse().unwrap());
    let app = holsdir::api::router(state);
    assert_eq!(send(&app, req).await.0, StatusCode::NO_CONTENT);
    while next_event(&mut socket).await.is_some() {}
    let again = connect(addr, &[("cookie", &cookie)]).await.err();
    assert_eq!(again, Some(StatusCode::UNAUTHORIZED));
}

/// More events at once than the bus holds: the client gets the full state, not a gap.
#[tokio::test]
async fn websocket_that_fell_behind_gets_a_fresh_snapshot() {
    let (addr, state, cookie) = serve().await;
    let mut socket = connect(addr, &[("cookie", &cookie)]).await.unwrap();
    assert_eq!(next_event(&mut socket).await.unwrap()["type"], "snapshot");
    // No await in between: the server's side of the socket can't keep up.
    for _ in 0..5000 {
        let paused = holsdir::events::Event::QueuePaused { paused: false };
        state.engine.bus().send(paused);
    }
    assert_eq!(next_event(&mut socket).await.unwrap()["type"], "snapshot");
}
