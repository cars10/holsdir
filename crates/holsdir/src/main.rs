use anyhow::Context;
use clap::{Parser, Subcommand};
use holsdir::Config;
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
    /// Exit 0 if the local server answers /healthz (for container health checks).
    Health,
    /// Set a new admin password and log out every session. Reads it from stdin.
    ResetPassword,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command.unwrap_or(Command::Serve) {
        Command::Openapi => {
            println!(
                "{}",
                serde_json::to_string_pretty(&holsdir::api::openapi())?
            );
            Ok(())
        }
        Command::Serve => serve().await,
        Command::Health => health(),
        Command::ResetPassword => reset_password().await,
    }
}

async fn reset_password() -> anyhow::Result<()> {
    let config = Config::load().context("loading config")?;
    let password = read_password("New admin password: ")?;
    if read_password("Repeat it: ")? != password {
        anyhow::bail!("the passwords don't match");
    }
    // The running server shares the database (WAL), so the new password works right away.
    let db = holsdir::db::connect(&config.data_dir)
        .await
        .map_err(|e| anyhow::anyhow!(e))
        .context("opening database")?;
    holsdir::api::auth::reset_password(&db, password).await?;
    println!("Password changed; all sessions are logged out.");
    Ok(())
}

/// One line from stdin, typed without echo when it is a terminal (`docker exec -it`).
fn read_password(prompt: &str) -> anyhow::Result<String> {
    use std::io::Write;
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    #[cfg(unix)]
    let restore = {
        use rustix::termios::{LocalModes, OptionalActions, isatty, tcgetattr, tcsetattr};
        let stdin = std::io::stdin();
        match isatty(&stdin) {
            true => {
                let saved = tcgetattr(&stdin)?;
                let mut quiet = saved.clone();
                quiet.local_modes -= LocalModes::ECHO;
                tcsetattr(&stdin, OptionalActions::Now, &quiet)?;
                Some(saved)
            }
            false => None,
        }
    };
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line);
    #[cfg(unix)]
    if let Some(saved) = restore {
        rustix::termios::tcsetattr(
            std::io::stdin(),
            rustix::termios::OptionalActions::Now,
            &saved,
        )?;
        eprintln!();
    }
    read?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

async fn serve() -> anyhow::Result<()> {
    let config = Config::load().context("loading config")?;
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_new(&config.log).unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    let db = holsdir::db::connect(&config.data_dir)
        .await
        .map_err(|e| anyhow::anyhow!(e))
        .context("opening database")?;
    let bind = config.bind;
    let webui = config.webui_enabled;
    let clicknload = config.clicknload_enabled.then_some(config.clicknload_bind);
    let vault = holsdir::db::vault::Vault::load_or_create(&config.data_dir)
        .context("loading secret key")?;
    // Used until a download folder is set in the settings; the image creates it.
    let default_downloads = std::path::PathBuf::from("/holsdir/downloads");
    let engine_cfg = holsdir::engine::EngineConfig::new(default_downloads, vault);
    let engine = holsdir::engine::Engine::start(db.clone(), Default::default(), engine_cfg)
        .await
        .context("starting download engine")?;
    let state = holsdir::api::AppState::new(db, config, engine.clone()).await?;
    let shutdown = state.shutdown.clone();
    if let Some(addr) = clicknload {
        spawn_clicknload(addr, engine.clone(), shutdown.clone()).await;
    }

    let mut app = holsdir::api::router(state);
    if webui {
        app = app.merge(webui::router());
    }

    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    tracing::info!(version = holsdir::VERSION, %bind, webui, "holsdir listening");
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

/// Not fatal when the port is taken (e.g. by JDownloader): holsdir runs without it.
async fn spawn_clicknload(
    addr: std::net::SocketAddr,
    engine: holsdir::engine::Engine,
    shutdown: tokio_util::sync::CancellationToken,
) {
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(err) => {
            tracing::warn!("click'n'load disabled: binding {addr}: {err}");
            return;
        }
    };
    tracing::info!(%addr, "click'n'load listening");
    let app = holsdir::api::clicknload::router(engine);
    tokio::spawn(async move {
        let serve = axum::serve(listener, app)
            .with_graceful_shutdown(async move { shutdown.cancelled().await });
        if let Err(err) = serve.await {
            tracing::warn!("click'n'load stopped: {err}");
        }
    });
}

fn health() -> anyhow::Result<()> {
    use std::io::{Read, Write};
    let config = Config::load().context("loading config")?;
    let port = config.bind.port();
    let mut s = std::net::TcpStream::connect_timeout(
        &([127, 0, 0, 1], port).into(),
        std::time::Duration::from_secs(3),
    )?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
    s.write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
    let mut res = String::new();
    s.read_to_string(&mut res)?;
    anyhow::ensure!(
        res.starts_with("HTTP/1.1 200") || res.starts_with("HTTP/1.0 200"),
        "unhealthy: {}",
        res.lines().next().unwrap_or("")
    );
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
