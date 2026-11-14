use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use holsdir_core::Settings;
use holsdir_core::settings::HosterLimits;
use serde_json::Value;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_settings, patch_settings))
}

#[utoipa::path(get, path = "/settings", tag = "settings", responses((status = 200, body = Settings)))]
async fn get_settings(State(state): State<AppState>) -> Json<Settings> {
    Json(state.engine.settings())
}

/// Any subset of `Settings`. Documentation only: the handler merges raw JSON so that
/// unknown keys can be rejected.
#[allow(dead_code)]
#[derive(ToSchema)]
pub struct SettingsPatch {
    paused: Option<bool>,
    max_parallel_downloads: Option<u32>,
    max_conns_per_file: Option<u32>,
    speed_limit_kib: Option<u64>,
    max_retries: Option<u32>,
    progress_interval_ms: Option<u64>,
    auto_confirm: Option<bool>,
    extract: Option<bool>,
    extract_cleanup: Option<holsdir_core::settings::Cleanup>,
    extract_max_depth: Option<u32>,
    max_parallel_extractions: Option<u32>,
    hooks: Option<Vec<holsdir_core::settings::Hook>>,
    hook_timeout_secs: Option<u64>,
    hosters: Option<BTreeMap<String, HosterLimits>>,
}

/// Updates any subset of settings. Changes apply immediately.
#[utoipa::path(patch, path = "/settings", tag = "settings", request_body = SettingsPatch,
    responses((status = 200, body = Settings), (status = 400, body = crate::error::ErrorBody)))]
async fn patch_settings(
    State(state): State<AppState>,
    Json(patch): Json<Value>,
) -> ApiResult<Json<Settings>> {
    let Value::Object(patch) = patch else {
        return Err(ApiError::BadRequest("expected a JSON object".into()));
    };
    let mut current =
        serde_json::to_value(state.engine.settings()).map_err(|_| ApiError::Internal)?;
    if let Value::Object(map) = &mut current {
        for (key, value) in patch {
            if !map.contains_key(&key) {
                return Err(ApiError::BadRequest(format!("unknown setting: {key}")));
            }
            map.insert(key, value);
        }
    }
    let settings: Settings =
        serde_json::from_value(current).map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(state.engine.update_settings(settings).await?))
}
