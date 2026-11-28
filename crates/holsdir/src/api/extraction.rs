use crate::model::LogEntry;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::api::error::ApiResult;
use crate::api::state::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(retry_extraction))
        .routes(routes!(get_passwords, set_passwords))
        .routes(routes!(package_log))
        .routes(routes!(log))
}

#[derive(Deserialize, ToSchema)]
pub struct RetryExtraction {
    /// Saved as the package password before retrying.
    pub password: Option<String>,
}

/// Extracts a package now: retries failed or password-blocked archives and extracts archives
/// that were skipped (e.g. extraction was off for it).
#[utoipa::path(post, path = "/packages/{id}/extract", tag = "extraction", params(("id" = Uuid, Path)),
    request_body = RetryExtraction,
    responses((status = 204), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn retry_extraction(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(req): Json<RetryExtraction>,
) -> ApiResult<StatusCode> {
    state
        .engine
        .retry_extraction(&id.to_string(), req.password.as_deref())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The archive password list, most useful first.
#[utoipa::path(get, path = "/passwords", tag = "extraction", responses((status = 200, body = Vec<String>)))]
async fn get_passwords(State(state): State<AppState>) -> ApiResult<Json<Vec<String>>> {
    Ok(Json(state.engine.passwords().await?))
}

/// Replaces the archive password list (usage statistics of kept passwords are preserved).
#[utoipa::path(put, path = "/passwords", tag = "extraction", request_body = Vec<String>,
    responses((status = 200, body = Vec<String>)))]
async fn set_passwords(
    State(state): State<AppState>,
    Json(list): Json<Vec<String>>,
) -> ApiResult<Json<Vec<String>>> {
    Ok(Json(state.engine.set_passwords(list).await?))
}

#[derive(Deserialize, IntoParams)]
pub struct LogQuery {
    /// Default 200, at most 1000.
    pub limit: Option<i64>,
}

/// A package's log, newest first: downloads, extraction, hook output.
#[utoipa::path(get, path = "/packages/{id}/log", tag = "extraction", params(("id" = Uuid, Path), LogQuery),
    responses((status = 200, body = Vec<LogEntry>)))]
async fn package_log(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<LogQuery>,
) -> ApiResult<Json<Vec<LogEntry>>> {
    Ok(Json(
        state
            .engine
            .log(Some(&id.to_string()), q.limit.unwrap_or(200))
            .await?,
    ))
}

/// The log across all packages, newest first.
#[utoipa::path(get, path = "/log", tag = "extraction", params(LogQuery), responses((status = 200, body = Vec<LogEntry>)))]
async fn log(
    State(state): State<AppState>,
    Query(q): Query<LogQuery>,
) -> ApiResult<Json<Vec<LogEntry>>> {
    Ok(Json(state.engine.log(None, q.limit.unwrap_or(200)).await?))
}
