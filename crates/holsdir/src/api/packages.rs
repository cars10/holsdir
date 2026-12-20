use crate::engine::{Intake, IntakeResult, Started};
use crate::model::PackageView;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde::Serialize;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::api::error::ApiResult;
use crate::api::state::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_packages, add_package))
        .routes(routes!(get_package, update_package, remove_package))
        .routes(routes!(confirm_package))
        .routes(routes!(add_dlc))
        .routes(routes!(pause_package))
        .routes(routes!(resume_package))
        .routes(routes!(redownload_package))
        .routes(routes!(organize_package))
        .routes(routes!(remove_links))
        .routes(routes!(move_links))
        .routes(routes!(recheck_links))
        .routes(routes!(finish_package))
        .routes(routes!(remove_link))
        .routes(routes!(pause_link))
        .routes(routes!(resume_link))
        .routes(routes!(redownload_link))
        .routes(routes!(replace_link))
}

/// All packages with their files.
#[utoipa::path(get, path = "/packages", tag = "packages",
    responses((status = 200, body = Vec<PackageView>)))]
async fn list_packages(State(state): State<AppState>) -> ApiResult<Json<Vec<PackageView>>> {
    Ok(Json(state.engine.packages().await?))
}

#[derive(Deserialize, ToSchema)]
pub struct AddLinks {
    /// Any text; every http(s) URL in it is used.
    pub text: Option<String>,
    #[serde(default)]
    pub urls: Vec<String>,
    /// Put all links into one package with this name. Default: grouped by file names.
    pub name: Option<String>,
    /// Archive password, used for extraction.
    pub password: Option<String>,
    /// Start right away instead of staging. Default: the `auto_confirm` setting.
    pub autostart: Option<bool>,
    /// Extract archives. Default: the `extract` setting.
    pub extract: Option<bool>,
    /// Organize when finished. Default: the `organize` setting.
    pub organize: Option<bool>,
    /// Reply 202 right away instead of after the links were checked; the outcome arrives on
    /// the WebSocket as `intake` and `intake_done` events.
    #[serde(default)]
    pub background: bool,
}

#[derive(Serialize, ToSchema)]
pub struct IntakeStarted {
    /// Matches the `intake` / `intake_done` events.
    #[schema(format = Uuid)]
    pub id: String,
}

/// 202 with the intake id, or 201 with the result once it's done.
async fn intake_reply(started: Started, background: bool) -> ApiResult<Response> {
    if background {
        return Ok((StatusCode::ACCEPTED, Json(IntakeStarted { id: started.id })).into_response());
    }
    Ok((StatusCode::CREATED, Json(started.finish().await?)).into_response())
}

/// Adds links: checks them and groups them into packages (staged unless `autostart`).
/// Folder links and links without a file name are checked with the hoster first, which can
/// take a while; `background` replies before that.
#[utoipa::path(post, path = "/packages", tag = "packages", request_body = AddLinks,
    responses((status = 201, body = IntakeResult), (status = 202, body = IntakeStarted),
              (status = 400, body = crate::api::error::ErrorBody)))]
async fn add_package(
    State(state): State<AppState>,
    Json(req): Json<AddLinks>,
) -> ApiResult<Response> {
    let intake = Intake {
        text: req.text,
        urls: req.urls,
        name: req.name,
        password: req.password,
        autostart: req.autostart,
        extract: req.extract,
        organize: req.organize,
        source: None,
    };
    intake_reply(state.engine.start_links(intake)?, req.background).await
}

#[derive(Deserialize, ToSchema)]
pub struct AddDlc {
    /// The container file's content.
    pub content: String,
    pub autostart: Option<bool>,
    /// Extract archives. Default: the `extract` setting.
    pub extract: Option<bool>,
    /// Organize when finished. Default: the `organize` setting.
    pub organize: Option<bool>,
    /// Reply 202 right away; see `AddLinks.background`.
    #[serde(default)]
    pub background: bool,
}

/// Imports a DLC container. Its key is exchanged with JDownloader's service; links stay local.
#[utoipa::path(post, path = "/containers/dlc", tag = "packages", request_body = AddDlc,
    responses((status = 201, body = IntakeResult), (status = 202, body = IntakeStarted),
              (status = 400, body = crate::api::error::ErrorBody)))]
async fn add_dlc(State(state): State<AppState>, Json(req): Json<AddDlc>) -> ApiResult<Response> {
    let started = state
        .engine
        .start_dlc(&req.content, req.autostart, (req.extract, req.organize));
    intake_reply(started, req.background).await
}

#[derive(Deserialize, IntoParams)]
pub struct StartQuery {
    /// False leaves the package paused; it starts when resumed. Default: true.
    pub start: Option<bool>,
}

/// Moves a staged package into the download list.
#[utoipa::path(post, path = "/packages/{id}/confirm", tag = "packages", params(("id" = Uuid, Path), StartQuery),
    responses((status = 204), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn confirm_package(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<StartQuery>,
) -> ApiResult<StatusCode> {
    state
        .engine
        .confirm_package(&id.to_string(), q.start.unwrap_or(true))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/packages/{id}", tag = "packages", params(("id" = Uuid, Path)),
    responses((status = 200, body = PackageView), (status = 404, body = crate::api::error::ErrorBody)))]
async fn get_package(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<PackageView>> {
    Ok(Json(state.engine.package(&id.to_string()).await?))
}

#[derive(Deserialize, ToSchema)]
pub struct UpdatePackage {
    /// Higher runs first.
    pub priority: Option<i64>,
    pub name: Option<String>,
    /// Archive/file password; an empty string clears it.
    pub password: Option<String>,
    /// Extract archives, overriding the `extract` setting.
    pub extract: Option<bool>,
    /// Organize when finished, overriding the `organize` setting.
    pub organize: Option<bool>,
}

/// Changes package properties.
#[utoipa::path(patch, path = "/packages/{id}", tag = "packages", params(("id" = Uuid, Path)),
    request_body = UpdatePackage,
    responses((status = 200, body = PackageView), (status = 404, body = crate::api::error::ErrorBody)))]
async fn update_package(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdatePackage>,
) -> ApiResult<Json<PackageView>> {
    if let Some(name) = &req.name {
        state.engine.rename_package(&id.to_string(), name).await?;
    }
    if let Some(password) = &req.password {
        state
            .engine
            .set_password(&id.to_string(), Some(password))
            .await?;
    }
    if let Some(priority) = req.priority {
        state.engine.set_priority(&id.to_string(), priority).await?;
    }
    if let Some(extract) = req.extract {
        state
            .engine
            .set_extract(&id.to_string(), Some(extract))
            .await?;
    }
    if let Some(organize) = req.organize {
        state
            .engine
            .set_organize(&id.to_string(), Some(organize))
            .await?;
    }
    Ok(Json(state.engine.package(&id.to_string()).await?))
}

#[derive(Deserialize, IntoParams)]
pub struct RemoveQuery {
    /// Also delete the finished package's directory. Partial downloads are always deleted.
    #[serde(default)]
    pub delete_files: bool,
}

/// Removes a package, stopping its downloads.
#[utoipa::path(delete, path = "/packages/{id}", tag = "packages",
    params(("id" = Uuid, Path), RemoveQuery),
    responses((status = 204), (status = 404, body = crate::api::error::ErrorBody)))]
async fn remove_package(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<RemoveQuery>,
) -> ApiResult<StatusCode> {
    state
        .engine
        .remove_package(&id.to_string(), q.delete_files)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stops the package's downloads; progress is kept.
#[utoipa::path(post, path = "/packages/{id}/pause", tag = "packages", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = crate::api::error::ErrorBody)))]
async fn pause_package(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.engine.pause_package(&id.to_string()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Queues paused and failed files again.
#[utoipa::path(post, path = "/packages/{id}/resume", tag = "packages", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = crate::api::error::ErrorBody)))]
async fn resume_package(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.engine.resume_package(&id.to_string()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes the package's files and downloads everything again from scratch.
#[utoipa::path(post, path = "/packages/{id}/redownload", tag = "packages", params(("id" = Uuid, Path), StartQuery),
    responses((status = 204), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn redownload_package(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<StartQuery>,
) -> ApiResult<StatusCode> {
    state
        .engine
        .redownload_package(&id.to_string(), q.start.unwrap_or(true))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Organizes a finished package now: renames and moves its videos into the media library.
#[utoipa::path(post, path = "/packages/{id}/organize", tag = "packages", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn organize_package(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.engine.organize_package(&id.to_string()).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct RemoveLinks {
    /// File ids; their packages must still be staged.
    pub ids: Vec<Uuid>,
}

/// Removes links from staged packages. A package left without links is removed too.
#[utoipa::path(post, path = "/links/remove", tag = "packages", request_body = RemoveLinks,
    responses((status = 204), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn remove_links(
    State(state): State<AppState>,
    Json(req): Json<RemoveLinks>,
) -> ApiResult<StatusCode> {
    let ids: Vec<String> = req.ids.iter().map(Uuid::to_string).collect();
    state.engine.remove_files(&ids).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct MoveLinks {
    /// File ids; their packages must still be staged.
    pub ids: Vec<Uuid>,
    /// Staged package to move them into (merge) ...
    pub package_id: Option<Uuid>,
    /// ... or the name of a new package (split); it takes password and settings from the
    /// package of the first link.
    pub new_name: Option<String>,
}

/// Moves links between staged packages: split some off into a new package, or merge them
/// into another. Packages left without links are removed.
#[utoipa::path(post, path = "/links/move", tag = "packages", request_body = MoveLinks,
    responses((status = 200, body = PackageView), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn move_links(
    State(state): State<AppState>,
    Json(req): Json<MoveLinks>,
) -> ApiResult<Json<PackageView>> {
    let ids: Vec<String> = req.ids.iter().map(Uuid::to_string).collect();
    let target = req.package_id.map(|u| u.to_string());
    Ok(Json(
        state
            .engine
            .move_files(&ids, target.as_deref(), req.new_name.as_deref())
            .await?,
    ))
}

/// Checks the package's links again (online status, name, size). Links online again are
/// queued again.
#[utoipa::path(post, path = "/packages/{id}/check", tag = "packages", params(("id" = Uuid, Path)),
    responses((status = 200, body = PackageView), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn recheck_links(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<PackageView>> {
    Ok(Json(state.engine.recheck_links(&id.to_string()).await?))
}

/// Removes one link of a started package and deletes its partial or downloaded file. A
/// package left without links is removed too.
#[utoipa::path(delete, path = "/links/{id}", tag = "packages", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn remove_link(State(state): State<AppState>, Path(id): Path<Uuid>) -> ApiResult<StatusCode> {
    state.engine.remove_link(&id.to_string()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stops one link of a started package; its progress is kept.
#[utoipa::path(post, path = "/links/{id}/pause", tag = "packages", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn pause_link(State(state): State<AppState>, Path(id): Path<Uuid>) -> ApiResult<StatusCode> {
    state.engine.pause_link(&id.to_string()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Queues a paused or failed link again, or retries a waiting one now.
#[utoipa::path(post, path = "/links/{id}/resume", tag = "packages", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn resume_link(State(state): State<AppState>, Path(id): Path<Uuid>) -> ApiResult<StatusCode> {
    state.engine.resume_link(&id.to_string()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes what was downloaded of one link and downloads it again from scratch.
#[utoipa::path(post, path = "/links/{id}/redownload", tag = "packages", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn redownload_link(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.engine.redownload_link(&id.to_string()).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
struct ReplaceLink {
    url: String,
}

/// Gives a queued, offline or failed link a new URL, e.g. from a mirror. It downloads from scratch;
/// in a staged package it's checked in the background instead.
#[utoipa::path(post, path = "/links/{id}/replace", tag = "packages", params(("id" = Uuid, Path)), request_body = ReplaceLink,
    responses((status = 204), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn replace_link(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(req): Json<ReplaceLink>,
) -> ApiResult<StatusCode> {
    state.engine.replace_link(&id.to_string(), &req.url).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Finishes a package that waits because files are missing or an extraction failed, with what is
/// there. Archives that weren't extracted stay as they are.
#[utoipa::path(post, path = "/packages/{id}/finish", tag = "packages", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 400, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn finish_package(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.engine.finish_package(&id.to_string()).await?;
    Ok(StatusCode::NO_CONTENT)
}
