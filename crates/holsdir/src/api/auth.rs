//! Admin password + session cookie for the web UI, bearer tokens for everything else.
//!
//! Cookie-authenticated requests that change state must carry the `x-holsdir-csrf` header.
//! Browsers can't add custom headers cross-site without a CORS preflight, which we never allow.

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::model::LogLevel;

use crate::api::error::{ApiError, ApiResult};
use crate::api::state::AppState;
use crate::db::auth as db;

pub const SESSION_COOKIE: &str = "holsdir_session";
pub const CSRF_HEADER: &str = "x-holsdir-csrf";
const SESSION_TTL_SECS: i64 = 30 * 24 * 3600;
const MIN_PASSWORD_LEN: usize = 8;
/// How long a wrong password blocks the next check.
const WRONG_PASSWORD_DELAY: Duration = Duration::from_secs(1);
/// How long a login waits for its turn.
const CHECK_WAIT: Duration = Duration::from_secs(10);

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(status))
        .routes(routes!(setup))
        .routes(routes!(login))
        .routes(routes!(logout))
}

/// Routes for the logged-in admin.
pub fn session_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(change_password))
        .routes(routes!(logout_all))
        .route_layer(middleware::from_fn(session_only))
}

pub fn random_token() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}

pub fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

async fn hash_password(password: String) -> ApiResult<String> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h: PasswordHash| h.to_string())
    })
    .await
    .map_err(|_| ApiError::Internal)?
    .map_err(|_| ApiError::Internal)
}

async fn verify_password(password: String, hash: String) -> bool {
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash)
            .map(|h| {
                Argon2::default()
                    .verify_password(password.as_bytes(), &h)
                    .is_ok()
            })
            .unwrap_or(false)
    })
    .await
    .unwrap_or(false)
}

/// Checks the admin password, one check at a time across all clients: each one takes 19 MB, and
/// a wrong password blocks the next check for a moment, which slows down guessing.
// shortcut: one queue for everyone, so a flood of wrong passwords also keeps the admin from
// logging in (open sessions go on); limit per client IP if that happens.
async fn check_password(state: &AppState, password: String) -> ApiResult<bool> {
    let turn = state.password_check.clone().acquire_owned();
    let permit = tokio::time::timeout(CHECK_WAIT, turn)
        .await
        .map_err(|_| ApiError::TooManyAttempts)?
        .map_err(|_| ApiError::Internal)?;
    let Some(hash) = db::admin_password_hash(&state.db).await? else {
        return Ok(false);
    };
    let (tx, rx) = oneshot::channel();
    let engine = state.engine.clone();
    // In its own task: a client that hangs up must not free the slot early.
    tokio::spawn(async move {
        let ok = verify_password(password, hash).await;
        let _ = tx.send(ok);
        if !ok {
            engine
                .write_log(None, LogLevel::Warn, "wrong admin password")
                .await;
            tokio::time::sleep(WRONG_PASSWORD_DELAY).await;
        }
        drop(permit);
    });
    rx.await.map_err(|_| ApiError::Internal)
}

fn check_length(password: &str) -> ApiResult<()> {
    if password.len() < MIN_PASSWORD_LEN {
        return Err(ApiError::BadRequest(format!(
            "password must be at least {MIN_PASSWORD_LEN} characters"
        )));
    }
    Ok(())
}

fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == SESSION_COOKIE)
        .map(|(_, v)| v)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

/// Marks a request authenticated by an API token rather than a web session.
#[derive(Clone, Copy)]
pub struct ViaToken;

/// Returns whether the caller used an API token.
async fn authenticate(state: &AppState, headers: &HeaderMap, method: &Method) -> ApiResult<bool> {
    if let Some(token) = bearer(headers) {
        return match db::use_token(&state.db, &sha256_hex(token)).await? {
            true => Ok(true),
            false => Err(ApiError::Unauthorized),
        };
    }
    let Some(cookie) = session_cookie(headers) else {
        return Err(ApiError::Unauthorized);
    };
    if !db::session_valid(&state.db, &sha256_hex(cookie)).await? {
        return Err(ApiError::Unauthorized);
    }
    if !method.is_safe() && !headers.contains_key(CSRF_HEADER) {
        return Err(ApiError::Forbidden("missing x-holsdir-csrf header"));
    }
    Ok(false)
}

pub async fn require_auth(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    match authenticate(&state, req.headers(), req.method()).await {
        Ok(via_token) => {
            if via_token {
                req.extensions_mut().insert(ViaToken);
            }
            next.run(req).await
        }
        Err(e) => e.into_response(),
    }
}

/// For routes a leaked API token must not reach: settings (hooks run shell commands), logs (they
/// show hook commands and output), tokens and the admin password. Runs inside `require_auth` and
/// before the request body is read.
pub async fn session_only(
    via_token: Option<Extension<ViaToken>>,
    req: Request,
    next: Next,
) -> Response {
    match via_token {
        Some(_) => {
            ApiError::Forbidden("only available when logged in to the web UI").into_response()
        }
        None => next.run(req).await,
    }
}

async fn start_session(state: &AppState) -> ApiResult<impl IntoResponse + use<>> {
    let token = random_token();
    db::create_session(&state.db, &sha256_hex(&token), SESSION_TTL_SECS).await?;
    let cookie = format!(
        "{SESSION_COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={SESSION_TTL_SECS}"
    );
    Ok(([(SET_COOKIE, cookie)], StatusCode::NO_CONTENT))
}

#[derive(Serialize, ToSchema)]
pub struct AuthStatus {
    /// True until the admin password has been set.
    pub setup_required: bool,
    pub authenticated: bool,
    /// The setup wizard step to resume (see `ONBOARDING_STEPS`); null once it is finished or
    /// skipped, and always null when not authenticated.
    pub onboarding: Option<String>,
}

/// Steps of the setup wizard after the password, in order.
pub const ONBOARDING_STEPS: [&str; 5] =
    ["accounts", "downloads", "extraction", "organize", "summary"];

/// Current authentication state of the caller.
#[utoipa::path(get, path = "/auth/status", tag = "auth",
    responses((status = 200, body = AuthStatus)))]
async fn status(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Json<AuthStatus>> {
    let setup_required = state.setup_token.lock().unwrap().is_some();
    let authenticated = authenticate(&state, &headers, &Method::GET).await.is_ok();
    let onboarding = match authenticated {
        true => db::onboarding(&state.db).await?,
        false => None,
    };
    Ok(Json(AuthStatus {
        setup_required,
        authenticated,
        onboarding,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct SetupRequest {
    /// The token printed to the server log on first start.
    pub setup_token: String,
    pub password: String,
}

/// Sets the admin password on first start and logs in.
#[utoipa::path(post, path = "/auth/setup", tag = "auth", request_body = SetupRequest,
    responses((status = 204, description = "Password set, session cookie issued"),
              (status = 400, body = crate::api::error::ErrorBody),
              (status = 409, body = crate::api::error::ErrorBody)))]
async fn setup(
    State(state): State<AppState>,
    Json(req): Json<SetupRequest>,
) -> ApiResult<Response> {
    check_length(&req.password)?;
    {
        let token = state.setup_token.lock().unwrap();
        match token.as_deref() {
            None => return Err(ApiError::Conflict("setup already done".into())),
            Some(t) if sha256_hex(t) != sha256_hex(&req.setup_token) => {
                return Err(ApiError::BadRequest("invalid setup token".into()));
            }
            Some(_) => {}
        }
    }
    let hash = hash_password(req.password).await?;
    // Take the token only now, so a failed hash leaves setup possible.
    if state.setup_token.lock().unwrap().take().is_none() {
        return Err(ApiError::Conflict("setup already done".into()));
    }
    db::set_admin_password_hash(&state.db, &hash).await?;
    db::set_onboarding(&state.db, Some(ONBOARDING_STEPS[0])).await?;
    state
        .engine
        .write_log(None, LogLevel::Info, "admin password set")
        .await;
    Ok(start_session(&state).await?.into_response())
}

/// Sets a new admin password and ends every session: `holsdir reset-password` in the container.
pub async fn reset_password(db: &sqlx::SqlitePool, password: String) -> anyhow::Result<()> {
    anyhow::ensure!(
        db::admin_password_hash(db).await?.is_some(),
        "no admin password set yet: set one in the web UI with the setup token from the log"
    );
    anyhow::ensure!(
        password.len() >= MIN_PASSWORD_LEN,
        "password must be at least {MIN_PASSWORD_LEN} characters"
    );
    let hash = hash_password(password)
        .await
        .map_err(|_| anyhow::anyhow!("hashing the password failed"))?;
    db::set_admin_password_hash(db, &hash).await?;
    db::delete_sessions(db, false).await?;
    Ok(())
}

#[derive(Deserialize, ToSchema)]
pub struct LoginRequest {
    pub password: String,
}

/// Logs in with the admin password and issues a session cookie.
#[utoipa::path(post, path = "/auth/login", tag = "auth", request_body = LoginRequest,
    responses((status = 204, description = "Session cookie issued"),
              (status = 401, body = crate::api::error::ErrorBody),
              (status = 429, body = crate::api::error::ErrorBody)))]
async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> ApiResult<Response> {
    if !check_password(&state, req.password).await? {
        return Err(ApiError::Unauthorized);
    }
    Ok(start_session(&state).await?.into_response())
}

/// Ends the current session.
#[utoipa::path(post, path = "/auth/logout", tag = "auth",
    responses((status = 204, description = "Session ended")))]
async fn logout(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(cookie) = session_cookie(&headers) {
        db::delete_session(&state.db, &sha256_hex(cookie)).await?;
    }
    Ok(clear_cookie())
}

fn clear_cookie() -> Response {
    let clear = format!("{SESSION_COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
    ([(SET_COOKIE, clear)], StatusCode::NO_CONTENT).into_response()
}

async fn end_all_sessions(state: &AppState) -> ApiResult<()> {
    db::delete_sessions(&state.db, false).await?;
    state.access_changed.send_replace(());
    Ok(())
}

#[derive(Deserialize, ToSchema)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

/// Changes the admin password and ends all other sessions; the caller gets a new one. API
/// tokens keep working. Not available with an API token.
#[utoipa::path(put, path = "/auth/password", tag = "auth", request_body = ChangePasswordRequest,
    responses((status = 204, description = "Password changed, new session cookie issued"),
              (status = 400, body = crate::api::error::ErrorBody),
              (status = 403, body = crate::api::error::ErrorBody),
              (status = 429, body = crate::api::error::ErrorBody)))]
async fn change_password(
    State(state): State<AppState>,
    Json(req): Json<ChangePasswordRequest>,
) -> ApiResult<Response> {
    check_length(&req.new_password)?;
    if !check_password(&state, req.current_password).await? {
        return Err(ApiError::BadRequest("current password is wrong".into()));
    }
    let hash = hash_password(req.new_password).await?;
    db::set_admin_password_hash(&state.db, &hash).await?;
    end_all_sessions(&state).await?;
    state
        .engine
        .write_log(None, LogLevel::Info, "admin password changed")
        .await;
    Ok(start_session(&state).await?.into_response())
}

/// Ends all sessions, including the caller's. API tokens keep working. Not available with an
/// API token.
#[utoipa::path(post, path = "/auth/logout-all", tag = "auth",
    responses((status = 204, description = "All sessions ended"),
              (status = 403, body = crate::api::error::ErrorBody)))]
async fn logout_all(State(state): State<AppState>) -> ApiResult<Response> {
    end_all_sessions(&state).await?;
    state
        .engine
        .write_log(None, LogLevel::Info, "all sessions logged out")
        .await;
    Ok(clear_cookie())
}
