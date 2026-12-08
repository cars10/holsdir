use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::Config;
use crate::engine::Engine;
use sqlx::SqlitePool;
use tokio::sync::{Semaphore, watch};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct AppState {
    pub db: SqlitePool,
    pub config: Arc<Config>,
    /// One-time token printed to the log on first start; required to set the admin password.
    pub setup_token: Arc<Mutex<Option<String>>>,
    /// One password check at a time (see `auth::check_password`).
    pub password_check: Arc<Semaphore>,
    /// Sent when sessions or tokens were revoked: open WebSockets close and have to log in again.
    pub access_changed: watch::Sender<()>,
    pub started: Instant,
    pub engine: Engine,
    /// Cancelled on shutdown so long-lived connections (WebSockets) close.
    pub shutdown: CancellationToken,
}

impl AppState {
    /// Builds the state and, if no admin password exists yet, generates a setup token.
    pub async fn new(db: SqlitePool, config: Config, engine: Engine) -> sqlx::Result<Self> {
        let needs_setup = crate::db::auth::admin_password_hash(&db).await?.is_none();
        let setup_token = needs_setup.then(crate::api::auth::random_token);
        if let Some(t) = &setup_token {
            // One multi-line event so the banner stays together even with concurrent logs.
            let bar = "#".repeat(72);
            tracing::warn!(
                // Token on the first line too, so a line-by-line search of the log finds it.
                "no admin password set; open the web UI and enter this setup token: {t}\n\
                 {bar}\n{bar}\n\n    {t}\n\n{bar}\n{bar}"
            );
        }
        crate::db::auth::delete_sessions(&db, true).await?;
        Ok(Self {
            db,
            config: Arc::new(config),
            setup_token: Arc::new(Mutex::new(setup_token)),
            password_check: Arc::new(Semaphore::new(1)),
            access_changed: watch::Sender::new(()),
            started: Instant::now(),
            engine,
            shutdown: CancellationToken::new(),
        })
    }
}
