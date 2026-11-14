use axum::Json;
use axum::extract::State;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::state::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(system))
}

#[derive(Serialize, ToSchema)]
pub struct SystemInfo {
    pub version: String,
    pub uptime_secs: u64,
    pub webui_enabled: bool,
    pub auth_enabled: bool,
    /// The 7-Zip binary used for extraction; null if none was found.
    pub extractor: Option<String>,
}

/// Server version and status.
#[utoipa::path(get, path = "/system", tag = "system",
    responses((status = 200, body = SystemInfo)))]
async fn system(State(state): State<AppState>) -> Json<SystemInfo> {
    Json(SystemInfo {
        version: holsdir_core::VERSION.into(),
        uptime_secs: state.started.elapsed().as_secs(),
        webui_enabled: state.config.webui.is_enabled(),
        auth_enabled: state.config.auth.is_enabled(),
        extractor: state.engine.extractor(),
    })
}
