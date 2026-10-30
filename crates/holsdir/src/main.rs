use anyhow::Context;
use clap::{Parser, Subcommand};
use holsdir_core::Config;
use tracing_subscriber::EnvFilter;

mod webui;

#[derive(Parser)]
#[command(version, about = "Fast, lightweight, self-hosted download manager")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server (default).
    Serve,
    /// Print the OpenAPI document as JSON.
    Openapi,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command.unwrap_or(Command::Serve) {
        Command::Openapi => {
            println!("{}", serde_json::to_string_pretty(&holsdir_api::openapi())?);
            Ok(())
        }
        Command::Serve => serve().await,
    }
}

async fn serve() -> anyhow::Result<()> {
    let config = Config::load().context("loading config")?;
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_new(&config.log).unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    if !config.auth.is_enabled() {
        tracing::warn!("authentication is DISABLED; only run this behind an authenticating proxy");
    }

    let db = holsdir_db::connect(&config.data_dir)
        .await
        .map_err(|e| anyhow::anyhow!(e))
        .context("opening database")?;
    let bind = config.bind;
    let webui = config.webui.is_enabled();
    let vault =
        holsdir_db::vault::Vault::load_or_create(&config.data_dir).context("loading secret key")?;
    let engine_cfg = holsdir_engine::EngineConfig::new(config.download_dir.clone(), vault);
    let engine = holsdir_engine::Engine::start(db.clone(), Default::default(), engine_cfg)
        .await
        .context("starting download engine")?;
    let state = holsdir_api::AppState::new(db, config, engine.clone()).await?;
    let shutdown = state.shutdown.clone();

    let mut app = holsdir_api::router(state);
    if webui {
        app = app.merge(webui::router());
    }

    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    tracing::info!(version = holsdir_core::VERSION, %bind, webui, "holsdir listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            tracing::info!("shutting down");
            shutdown.cancel();
        })
        .await?;
    engine.shutdown().await;
    tracing::info!("shut down");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async { tokio::signal::ctrl_c().await.ok() };
    #[cfg(unix)]
    let term = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler")
            .recv()
            .await
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<Option<()>>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}
