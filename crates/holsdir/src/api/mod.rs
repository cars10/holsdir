//! HTTP API: `/api/v1` (REST), `/api/openapi.json`, `/api/docs` and `/healthz`.

use axum::routing::get;
use axum::{Router, middleware};
use utoipa::openapi::OpenApi;
use utoipa::openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa_axum::router::OpenApiRouter;
use utoipa_swagger_ui::{Config, SwaggerUi};

mod accounts;
pub mod auth;
pub mod clicknload;
mod error;
mod extraction;
mod log;
mod packages;
mod settings;
mod state;
mod system;
mod tokens;
mod ws;

pub use state::AppState;

#[derive(utoipa::OpenApi)]
#[openapi(
    info(title = "holsdir", description = "holsdir download manager API"),
    components(schemas(crate::events::Event)),
    modifiers(&SecuritySchemes),
    security(("bearer" = []), ("session" = []))
)]
struct ApiDoc;

struct SecuritySchemes;

impl utoipa::Modify for SecuritySchemes {
    fn modify(&self, openapi: &mut OpenApi) {
        let c = openapi.components.get_or_insert_default();
        c.add_security_scheme(
            "bearer",
            SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer).build()),
        );
        c.add_security_scheme(
            "session",
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new(auth::SESSION_COOKIE))),
        );
    }
}

fn public() -> OpenApiRouter<AppState> {
    auth::router()
}

fn protected() -> OpenApiRouter<AppState> {
    system::router()
        .merge(auth::session_router())
        .merge(tokens::router())
        .merge(packages::router())
        .merge(accounts::router())
        .merge(extraction::router())
        .merge(log::router())
        .merge(settings::router())
        .merge(ws::router())
}

/// The full OpenAPI document; also used by `holsdir openapi` to generate the TS client.
pub fn openapi() -> OpenApi {
    let mut doc = OpenApiRouter::with_openapi(<ApiDoc as utoipa::OpenApi>::openapi())
        .nest("/api/v1", public().merge(protected()))
        .split_for_parts()
        .1;
    doc.info.version = crate::VERSION.into();
    doc
}

/// API routes with auth applied. The web UI is mounted separately by the binary.
pub fn router(state: AppState) -> Router {
    let (public, _) = public().split_for_parts();
    let (protected, _) = protected().split_for_parts();
    let protected = protected.route_layer(middleware::from_fn_with_state(
        state.clone(),
        auth::require_auth,
    ));
    // The base layout has no logo bar. Without "none" the page sends the spec's address to
    // Swagger's online validator.
    let docs = SwaggerUi::new("/api/docs")
        .url("/api/openapi.json", openapi())
        .config(Config::default().use_base_layout().validator_url("none"));

    Router::new()
        .nest("/api/v1", public.merge(protected))
        .merge(docs)
        .route("/healthz", get(|| async { "ok" }))
        .with_state(state)
}
