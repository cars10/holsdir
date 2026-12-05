//! Click'n'Load: the local endpoint (port 9666) that link sites post their links to, as they
//! do for JDownloader.
//!
//! Any web page can make the browser post here, and the protocol has no authentication, so
//! links always land staged in the link grabber: nothing starts until confirmed in the UI.

use axum::Router;
use axum::extract::{Form, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;

use crate::engine::{Engine, EngineError, Intake};

pub fn router(engine: Engine) -> Router {
    Router::new()
        .route("/", get(|| async { "JDownloader" }))
        .route("/jdcheck.js", get(jdcheck))
        .route("/crossdomain.xml", get(crossdomain))
        .route("/flash/add", post(add))
        .route("/flash/addcrypted", post(add_dlc))
        .route("/flash/addcrypted2", post(add_crypted))
        .layer(middleware::from_fn(cors))
        .with_state(engine)
}

#[derive(Deserialize)]
struct Links {
    #[serde(default)]
    urls: String,
    #[serde(default)]
    crypted: String,
    #[serde(default)]
    jk: String,
    #[serde(default)]
    package: String,
    /// One per line; the first one becomes the package password.
    #[serde(default)]
    passwords: String,
}

impl Links {
    fn intake(&self) -> Intake {
        let non_empty = |s: &str| Some(s.trim()).filter(|s| !s.is_empty()).map(String::from);
        Intake {
            name: non_empty(&self.package),
            password: self.passwords.lines().find_map(non_empty),
            autostart: Some(false),
            source: Some("Click'n'Load"),
            ..Default::default()
        }
    }
}

async fn add(State(engine): State<Engine>, Form(links): Form<Links>) -> Response {
    let intake = Intake {
        text: Some(links.urls.clone()),
        ..links.intake()
    };
    reply(engine.add_links(intake).await.map(drop))
}

async fn add_crypted(State(engine): State<Engine>, Form(links): Form<Links>) -> Response {
    let urls = match holsdir_hosters::cnl::decrypt(&links.jk, &links.crypted) {
        Ok(urls) => urls,
        Err(err) => return reply(Err(EngineError::Invalid(err.to_string()))),
    };
    let intake = Intake {
        urls,
        ..links.intake()
    };
    reply(engine.add_links(intake).await.map(drop))
}

/// Click'n'Load v1: the posted `crypted` field is a whole DLC container.
async fn add_dlc(State(engine): State<Engine>, Form(links): Form<Links>) -> Response {
    reply(
        engine
            .add_dlc(&links.crypted, Some(false), (None, None))
            .await
            .map(drop),
    )
}

/// The protocol's answers are plain text lines.
fn reply(result: Result<(), EngineError>) -> Response {
    match result {
        Ok(()) => "success\r\n".into_response(),
        Err(err) => {
            tracing::warn!("click'n'load rejected: {err}");
            (StatusCode::BAD_REQUEST, format!("failed {err}\r\n")).into_response()
        }
    }
}

/// Sites probe for a running JDownloader by loading this script.
async fn jdcheck() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript")],
        "jdownloader=true;\nvar version='holsdir';\n",
    )
}

async fn crossdomain() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/xml")],
        r#"<?xml version="1.0"?>
<!DOCTYPE cross-domain-policy SYSTEM "http://www.macromedia.com/xml/dtds/cross-domain-policy.dtd">
<cross-domain-policy><allow-access-from domain="*" /></cross-domain-policy>
"#,
    )
}

/// Pages on other origins post here; browsers also ask before a public page may reach a
/// local address (Private Network Access), so preflights get an answer too.
async fn cors(req: Request, next: Next) -> Response {
    let mut res = if req.method() == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(req).await
    };
    let h = res.headers_mut();
    let any = HeaderValue::from_static("*");
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, any.clone());
    h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, any);
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    h.insert(
        "access-control-allow-private-network",
        HeaderValue::from_static("true"),
    );
    res
}
