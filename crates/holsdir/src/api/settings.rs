use std::collections::BTreeMap;

use crate::Settings;
use crate::settings::HosterLimits;
use axum::extract::State;
use axum::{Extension, Json};
use serde_json::Value;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::api::auth::ViaToken;
use crate::api::error::{ApiError, ApiResult};
use crate::api::state::AppState;
use crate::engine::EngineError;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_settings, patch_settings))
        .routes(routes!(organize_preview))
        .routes(routes!(set_onboarding))
}

/// Settings hold hooks (shell commands), folders and the TMDB key, so they are only for
/// web UI sessions: a leaked API token must not be able to read or change them.
fn session_only(via_token: Option<Extension<ViaToken>>) -> ApiResult<()> {
    match via_token {
        Some(_) => Err(ApiError::Forbidden(
            "settings are only available when logged in to the web UI",
        )),
        None => Ok(()),
    }
}

/// Current settings. Not available with an API token.
#[utoipa::path(get, path = "/settings", tag = "settings",
    responses((status = 200, body = Settings), (status = 403, body = crate::api::error::ErrorBody)))]
async fn get_settings(
    State(state): State<AppState>,
    via_token: Option<Extension<ViaToken>>,
) -> ApiResult<Json<Settings>> {
    session_only(via_token)?;
    Ok(Json(state.engine.settings()))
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
    /// Null resets to extracting into the package folder.
    extract_dir: Option<String>,
    /// Null resets to `/holsdir/downloads`.
    download_dir: Option<String>,
    extract_cleanup: Option<crate::settings::Cleanup>,
    organize: Option<bool>,
    movies_dir: Option<String>,
    series_dir: Option<String>,
    unsorted_dir: Option<String>,
    movie_template: Option<String>,
    series_template: Option<String>,
    unsorted_template: Option<String>,
    organize_language: Option<String>,
    tmdb_api_key: Option<String>,
    extract_max_depth: Option<u32>,
    max_parallel_extractions: Option<u32>,
    /// 0 = all cores.
    extract_threads: Option<u32>,
    extract_priority: Option<crate::settings::Priority>,
    hooks: Option<Vec<crate::settings::Hook>>,
    hook_timeout_secs: Option<u64>,
    hosters: Option<BTreeMap<String, HosterLimits>>,
}

/// Updates any subset of settings. Changes apply immediately. Not available with an API token.
#[utoipa::path(patch, path = "/settings", tag = "settings", request_body = SettingsPatch,
    responses((status = 200, body = Settings), (status = 400, body = crate::api::error::ErrorBody),
              (status = 403, body = crate::api::error::ErrorBody)))]
async fn patch_settings(
    State(state): State<AppState>,
    via_token: Option<Extension<ViaToken>>,
    Json(patch): Json<Value>,
) -> ApiResult<Json<Settings>> {
    session_only(via_token)?;
    let Value::Object(patch) = patch else {
        return Err(ApiError::BadRequest("expected a JSON object".into()));
    };
    // Merged inside the engine's write lock: a concurrent patch (say, pause from the footer)
    // is not reverted by this one's stale copy.
    let settings = state
        .engine
        .modify_settings(|current| {
            let Ok(Value::Object(mut map)) = serde_json::to_value(current) else {
                return Err(EngineError::Invalid("settings are not an object".into()));
            };
            for (key, value) in patch {
                if !map.contains_key(&key) {
                    return Err(EngineError::Invalid(format!("unknown setting: {key}")));
                }
                map.insert(key, value);
            }
            serde_json::from_value(Value::Object(map))
                .map_err(|e| EngineError::Invalid(e.to_string()))
        })
        .await?;
    Ok(Json(settings))
}

#[derive(serde::Deserialize, ToSchema)]
pub struct PreviewRequest {
    movies_dir: Option<String>,
    series_dir: Option<String>,
    unsorted_dir: Option<String>,
    movie_template: String,
    series_template: String,
    unsorted_template: String,
}

/// A rendered example path, or why the template is invalid.
#[derive(serde::Serialize, ToSchema)]
pub struct Rendered {
    path: Option<String>,
    error: Option<String>,
}

#[derive(serde::Serialize, ToSchema)]
pub struct Placeholder {
    name: &'static str,
    description: &'static str,
}

#[derive(serde::Serialize, ToSchema)]
pub struct Preview {
    movie: Rendered,
    series: Rendered,
    unsorted: Rendered,
    placeholders: Vec<Placeholder>,
}

/// Renders the organize templates with example releases (a movie, an episode, an unknown file).
#[utoipa::path(post, path = "/organize/preview", tag = "settings", request_body = PreviewRequest,
    responses((status = 200, body = Preview)))]
async fn organize_preview(Json(req): Json<PreviewRequest>) -> Json<Preview> {
    fn dir(d: &Option<String>) -> Option<&str> {
        d.as_deref().filter(|d| !d.trim().is_empty())
    }
    let [movie, series, unsorted] = crate::engine::organize::preview([
        (dir(&req.movies_dir), &req.movie_template),
        (dir(&req.series_dir), &req.series_template),
        (dir(&req.unsorted_dir), &req.unsorted_template),
    ])
    .map(|r| match r {
        Ok(path) => Rendered {
            path: Some(path),
            error: None,
        },
        Err(e) => Rendered {
            path: None,
            error: Some(e),
        },
    });
    Json(Preview {
        movie,
        series,
        unsorted,
        placeholders: crate::engine::organize::template::PLACEHOLDERS
            .iter()
            .map(|(name, description)| Placeholder { name, description })
            .collect(),
    })
}

#[derive(serde::Deserialize, ToSchema)]
pub struct OnboardingRequest {
    /// The wizard step to resume at; null finishes or skips the wizard for good.
    step: Option<String>,
}

/// Records the setup wizard step the admin is on, or ends the wizard. Not available with an
/// API token.
#[utoipa::path(put, path = "/settings/onboarding", tag = "settings", request_body = OnboardingRequest,
    responses((status = 204, description = "Saved"), (status = 400, body = crate::api::error::ErrorBody),
              (status = 403, body = crate::api::error::ErrorBody)))]
async fn set_onboarding(
    State(state): State<AppState>,
    via_token: Option<Extension<ViaToken>>,
    Json(req): Json<OnboardingRequest>,
) -> ApiResult<axum::http::StatusCode> {
    session_only(via_token)?;
    if let Some(step) = &req.step
        && !crate::api::auth::ONBOARDING_STEPS.contains(&step.as_str())
    {
        return Err(ApiError::BadRequest(format!("unknown setup step: {step}")));
    }
    crate::db::auth::set_onboarding(&state.db, req.step.as_deref()).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
