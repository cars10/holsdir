use axum::Json;
use axum::extract::{Path, Query, State};
use axum::middleware;
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::api::auth::session_only;
use crate::api::error::{ApiError, ApiResult};
use crate::api::state::AppState;
use crate::db::log::Filter;
use crate::model::{LogEntry, LogLevel};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(log))
        .routes(routes!(package_log))
        // Logs show hook commands and their output.
        .route_layer(middleware::from_fn(session_only))
}

#[derive(Deserialize, IntoParams)]
pub struct LogQuery {
    /// Only this package's entries.
    #[param(format = Uuid)]
    pub package: Option<String>,
    /// Comma-separated levels, e.g. `error,warn`; default all.
    pub level: Option<String>,
    /// Text in the message or package name, case ignored.
    pub q: Option<String>,
    /// Only entries with a smaller id: the next (older) page.
    pub before: Option<i64>,
    /// Only entries with a larger id: what's new since the last call.
    pub after: Option<i64>,
    /// Default 200, at most 1000.
    pub limit: Option<i64>,
}

impl LogQuery {
    fn filter(self) -> Result<Filter, ApiError> {
        let levels = self
            .level
            .iter()
            .flat_map(|l| l.split(','))
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| {
                serde_json::from_value::<LogLevel>(serde_json::Value::String(l.into()))
                    .map_err(|_| ApiError::BadRequest(format!("unknown log level {l:?}")))
            })
            .collect::<Result<_, _>>()?;
        Ok(Filter {
            package_id: self.package,
            levels,
            text: self.q,
            before: self.before,
            after: self.after,
            limit: self.limit.unwrap_or(200).clamp(1, 1000),
        })
    }
}

/// The log, newest first: downloads, extraction, organizing, user actions and hook output.
/// Not available with an API token.
#[utoipa::path(get, path = "/log", tag = "log", params(LogQuery),
    responses((status = 200, body = Vec<LogEntry>), (status = 400, body = crate::api::error::ErrorBody),
              (status = 403, body = crate::api::error::ErrorBody)))]
async fn log(
    State(state): State<AppState>,
    Query(q): Query<LogQuery>,
) -> ApiResult<Json<Vec<LogEntry>>> {
    Ok(Json(state.engine.log(&q.filter()?).await?))
}

/// One package's log, newest first; also for removed packages. `package` is ignored. Not
/// available with an API token.
#[utoipa::path(get, path = "/packages/{id}/log", tag = "log", params(("id" = Uuid, Path), LogQuery),
    responses((status = 200, body = Vec<LogEntry>), (status = 400, body = crate::api::error::ErrorBody),
              (status = 403, body = crate::api::error::ErrorBody)))]
async fn package_log(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<LogQuery>,
) -> ApiResult<Json<Vec<LogEntry>>> {
    let mut f = q.filter()?;
    f.package_id = Some(id.to_string());
    Ok(Json(state.engine.log(&f).await?))
}
