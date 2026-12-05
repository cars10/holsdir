//! Admin password + session cookie for the web UI, bearer tokens for everything else.
//!
//! Cookie-authenticated requests that change state must carry the `x-holsdir-csrf` header.
//! Browsers can't add custom headers cross-site without a CORS preflight, which we never allow.

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::Json;
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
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

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(status))
        .routes(routes!(setup))
        .routes(routes!(login))
        .routes(routes!(logout))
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

/// Marks a request authenticated by an API token rather than a web session. Settings (hooks
/// run shell commands) are session-only, so a leaked token isn't a shell.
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
    if req.password.len() < MIN_PASSWORD_LEN {
        return Err(ApiError::BadRequest(format!(
            "password must be at least {MIN_PASSWORD_LEN} characters"
        )));
    }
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
              (status = 401, body = crate::api::error::ErrorBody)))]
async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> ApiResult<Response> {
    let Some(hash) = db::admin_password_hash(&state.db).await? else {
        return Err(ApiError::Unauthorized);
    };
    if !verify_password(req.password, hash).await {
        state
            .engine
            .write_log(None, LogLevel::Warn, "failed login attempt")
            .await;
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
    let clear = format!("{SESSION_COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
    Ok(([(SET_COOKIE, clear)], StatusCode::NO_CONTENT).into_response())
}
