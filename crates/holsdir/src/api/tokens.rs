use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::middleware;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::api::auth::{random_token, session_only, sha256_hex};
use crate::api::error::{ApiError, ApiResult};
use crate::api::state::AppState;
use crate::db::auth::{self as db, ApiToken};
use crate::model::LogLevel;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_tokens, create_token))
        .routes(routes!(delete_token))
        .route_layer(middleware::from_fn(session_only))
}

/// Lists API tokens. Token values are never returned after creation. Not available with an
/// API token.
#[utoipa::path(get, path = "/tokens", tag = "tokens",
    responses((status = 200, body = Vec<ApiToken>), (status = 403, body = crate::api::error::ErrorBody)))]
async fn list_tokens(State(state): State<AppState>) -> ApiResult<Json<Vec<ApiToken>>> {
    Ok(Json(db::list_tokens(&state.db).await?))
}

#[derive(Deserialize, ToSchema)]
pub struct CreateTokenRequest {
    pub name: String,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedToken {
    #[serde(flatten)]
    pub info: ApiToken,
    /// The bearer token. Shown once; only its hash is stored.
    pub token: String,
}

/// Creates a named API token. Not available with an API token.
#[utoipa::path(post, path = "/tokens", tag = "tokens", request_body = CreateTokenRequest,
    responses((status = 201, body = CreatedToken), (status = 400, body = crate::api::error::ErrorBody),
              (status = 403, body = crate::api::error::ErrorBody)))]
async fn create_token(
    State(state): State<AppState>,
    Json(req): Json<CreateTokenRequest>,
) -> ApiResult<(StatusCode, Json<CreatedToken>)> {
    let name = req.name.trim();
    if name.is_empty() || name.len() > 64 {
        return Err(ApiError::BadRequest("name must be 1-64 characters".into()));
    }
    let token = random_token();
    let info = db::create_token(&state.db, name, &sha256_hex(&token)).await?;
    let msg = format!("API token \"{name}\" created");
    state.engine.write_log(None, LogLevel::Info, &msg).await;
    Ok((StatusCode::CREATED, Json(CreatedToken { info, token })))
}

/// Revokes an API token. Not available with an API token.
#[utoipa::path(delete, path = "/tokens/{id}", tag = "tokens",
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 403, body = crate::api::error::ErrorBody), (status = 404, body = crate::api::error::ErrorBody)))]
async fn delete_token(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let name = db::list_tokens(&state.db)
        .await?
        .into_iter()
        .find(|t| t.id == id.to_string())
        .map(|t| t.name);
    match db::delete_token(&state.db, &id.to_string()).await? {
        true => {
            let msg = format!("API token \"{}\" revoked", name.unwrap_or_default());
            state.engine.write_log(None, LogLevel::Info, &msg).await;
            state.access_changed.send_replace(());
            Ok(StatusCode::NO_CONTENT)
        }
        false => Err(ApiError::NotFound),
    }
}
