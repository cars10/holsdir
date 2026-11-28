use axum::Json;
use axum::extract::State;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::api::state::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(system))
}

#[derive(Serialize, ToSchema)]
pub struct SystemInfo {
    pub version: String,
    pub uptime_secs: u64,
    pub webui_enabled: bool,
    pub auth_enabled: bool,
    /// The 7-Zip binary used for extraction; null if none was found.
    pub extractor: Option<String>,
    /// The MediaInfo binary used for quality tags; null if none was found.
    pub mediainfo: Option<String>,
    /// Where finished downloads go (the setting, or its default).
    pub download_dir: String,
    /// Free space where downloads and (if set apart) extracted files go.
    pub disks: Vec<Disk>,
}

#[derive(Serialize, ToSchema)]
pub struct Disk {
    /// "downloads" or "extract".
    pub role: String,
    pub path: String,
    /// Bytes available to holsdir.
    pub free: u64,
    pub total: u64,
}

#[cfg(unix)]
fn disk(role: &str, path: &std::path::Path) -> Option<Disk> {
    let s = rustix::fs::statvfs(path).ok()?;
    Some(Disk {
        role: role.into(),
        path: path.display().to_string(),
        free: s.f_bavail * s.f_frsize,
        total: s.f_blocks * s.f_frsize,
    })
}

#[cfg(not(unix))]
fn disk(_: &str, _: &std::path::Path) -> Option<Disk> {
    None
}

/// Server version and status.
#[utoipa::path(get, path = "/system", tag = "system",
    responses((status = 200, body = SystemInfo)))]
async fn system(State(state): State<AppState>) -> Json<SystemInfo> {
    Json(SystemInfo {
        version: crate::VERSION.into(),
        uptime_secs: state.started.elapsed().as_secs(),
        webui_enabled: state.config.webui.is_enabled(),
        auth_enabled: state.config.auth.is_enabled(),
        extractor: state.engine.extractor(),
        mediainfo: state.engine.mediainfo(),
        download_dir: state.engine.download_dir().display().to_string(),
        disks: [
            Some(("downloads", state.engine.download_dir())),
            state
                .engine
                .settings()
                .extract_dir
                .map(|d| ("extract", d.into())),
        ]
        .into_iter()
        .flatten()
        .filter_map(|(role, path)| disk(role, &path))
        .collect(),
    })
}
