use std::sync::{Arc, Mutex};
use std::time::Instant;

use holsdir_core::Config;
use holsdir_engine::Engine;
use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct AppState {
    pub db: SqlitePool,
    pub config: Arc<Config>,
    /// One-time token printed to the log on first start; required to set the admin password.
    pub setup_token: Arc<Mutex<Option<String>>>,
    pub started: Instant,
    pub engine: Engine,
    /// Cancelled on shutdown so long-lived connections (WebSockets) close.
    pub shutdown: CancellationToken,
}

impl AppState {
    /// Builds the state and, if no admin password exists yet, generates a setup token.
    pub async fn new(db: SqlitePool, config: Config, engine: Engine) -> sqlx::Result<Self> {
        let needs_setup =
            config.auth.is_enabled() && holsdir_db::auth::admin_password_hash(&db).await?.is_none();
        let setup_token = needs_setup.then(crate::auth::random_token);
        if let Some(t) = &setup_token {
            tracing::warn!("no admin password set; open the web UI and enter setup token: {t}");
        }
        holsdir_db::auth::delete_sessions(&db, true).await?;
        Ok(Self {
            db,
            config: Arc::new(config),
            setup_token: Arc::new(Mutex::new(setup_token)),
            started: Instant::now(),
            engine,
            shutdown: CancellationToken::new(),
        })
    }
}
