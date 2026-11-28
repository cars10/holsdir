use crate::db::accounts::Account;
use crate::engine::{AccountInput, AccountPatch};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use holsdir_hosters::ServiceInfo;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::api::error::ApiResult;
use crate::api::state::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(services))
        .routes(routes!(list_accounts, add_account))
        .routes(routes!(update_account, remove_account))
        .routes(routes!(check_account))
}

/// Supported hosters and debrid services, with what their account fields mean.
#[utoipa::path(get, path = "/services", tag = "accounts", responses((status = 200, body = Vec<ServiceInfo>)))]
async fn services(State(state): State<AppState>) -> Json<Vec<ServiceInfo>> {
    Json(
        state
            .engine
            .registry()
            .services()
            .into_iter()
            .filter(|s| s.id != "direct")
            .collect(),
    )
}

#[utoipa::path(get, path = "/accounts", tag = "accounts", responses((status = 200, body = Vec<Account>)))]
async fn list_accounts(State(state): State<AppState>) -> ApiResult<Json<Vec<Account>>> {
    Ok(Json(state.engine.accounts().await?))
}

/// Adds an account. Secrets are stored encrypted and never returned. The login is checked in
/// the background: `account_checking`, then an `account` event with the result.
#[utoipa::path(post, path = "/accounts", tag = "accounts", request_body = AccountInput,
    responses((status = 201, body = Account), (status = 400, body = crate::api::error::ErrorBody)))]
async fn add_account(
    State(state): State<AppState>,
    Json(input): Json<AccountInput>,
) -> ApiResult<(StatusCode, Json<Account>)> {
    Ok((
        StatusCode::CREATED,
        Json(state.engine.add_account(input).await?),
    ))
}

/// Changes an account; new credentials are checked in the background (see adding).
#[utoipa::path(patch, path = "/accounts/{id}", tag = "accounts", params(("id" = Uuid, Path)), request_body = AccountPatch,
    responses((status = 200, body = Account), (status = 404, body = crate::api::error::ErrorBody)))]
async fn update_account(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(patch): Json<AccountPatch>,
) -> ApiResult<Json<Account>> {
    Ok(Json(
        state.engine.update_account(&id.to_string(), patch).await?,
    ))
}

#[utoipa::path(delete, path = "/accounts/{id}", tag = "accounts", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = crate::api::error::ErrorBody)))]
async fn remove_account(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.engine.remove_account(&id.to_string()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Starts a check: logs in again and refreshes status, expiry and traffic. Returns the account
/// as it was; the result arrives as an `account` event.
#[utoipa::path(post, path = "/accounts/{id}/check", tag = "accounts", params(("id" = Uuid, Path)),
    responses((status = 200, body = Account), (status = 404, body = crate::api::error::ErrorBody)))]
async fn check_account(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Account>> {
    Ok(Json(state.engine.check_account(&id.to_string()).await?))
}
