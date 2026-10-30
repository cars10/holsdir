use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use holsdir_core::model::PackageView;
use holsdir_engine::NewPackage;
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::error::ApiResult;
use crate::state::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_packages, add_package))
        .routes(routes!(get_package, update_package, remove_package))
        .routes(routes!(pause_package))
        .routes(routes!(resume_package))
}

/// All packages with their files.
#[utoipa::path(get, path = "/packages", tag = "packages",
    responses((status = 200, body = Vec<PackageView>)))]
async fn list_packages(State(state): State<AppState>) -> ApiResult<Json<Vec<PackageView>>> {
    Ok(Json(state.engine.packages().await?))
}

#[derive(Deserialize, ToSchema)]
pub struct AddPackage {
    /// Defaults to a name derived from the first file.
    pub name: Option<String>,
    pub urls: Vec<String>,
    /// Archive password, used for extraction.
    pub password: Option<String>,
}

/// Adds a package and queues its files.
#[utoipa::path(post, path = "/packages", tag = "packages", request_body = AddPackage,
    responses((status = 201, body = PackageView), (status = 400, body = crate::error::ErrorBody)))]
async fn add_package(
    State(state): State<AppState>,
    Json(req): Json<AddPackage>,
) -> ApiResult<(StatusCode, Json<PackageView>)> {
    let p = state
        .engine
        .add_package(NewPackage {
            name: req.name,
            urls: req.urls,
            password: req.password,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(p)))
}

#[utoipa::path(get, path = "/packages/{id}", tag = "packages", params(("id" = i64, Path)),
    responses((status = 200, body = PackageView), (status = 404, body = crate::error::ErrorBody)))]
async fn get_package(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<PackageView>> {
    Ok(Json(state.engine.package(id).await?))
}

#[derive(Deserialize, ToSchema)]
pub struct UpdatePackage {
    /// Higher runs first.
    pub priority: Option<i64>,
}

/// Changes package properties.
#[utoipa::path(patch, path = "/packages/{id}", tag = "packages", params(("id" = i64, Path)),
    request_body = UpdatePackage,
    responses((status = 200, body = PackageView), (status = 404, body = crate::error::ErrorBody)))]
async fn update_package(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<UpdatePackage>,
) -> ApiResult<Json<PackageView>> {
    if let Some(priority) = req.priority {
        state.engine.set_priority(id, priority).await?;
    }
    Ok(Json(state.engine.package(id).await?))
}

#[derive(Deserialize, IntoParams)]
pub struct RemoveQuery {
    /// Also delete the finished package's directory. Partial downloads are always deleted.
    #[serde(default)]
    pub delete_files: bool,
}

/// Removes a package, stopping its downloads.
#[utoipa::path(delete, path = "/packages/{id}", tag = "packages",
    params(("id" = i64, Path), RemoveQuery),
    responses((status = 204), (status = 404, body = crate::error::ErrorBody)))]
async fn remove_package(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<RemoveQuery>,
) -> ApiResult<StatusCode> {
    state.engine.remove_package(id, q.delete_files).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stops the package's downloads; progress is kept.
#[utoipa::path(post, path = "/packages/{id}/pause", tag = "packages", params(("id" = i64, Path)),
    responses((status = 204), (status = 404, body = crate::error::ErrorBody)))]
async fn pause_package(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    state.engine.pause_package(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Queues paused and failed files again.
#[utoipa::path(post, path = "/packages/{id}/resume", tag = "packages", params(("id" = i64, Path)),
    responses((status = 204), (status = 404, body = crate::error::ErrorBody)))]
async fn resume_package(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    state.engine.resume_package(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
