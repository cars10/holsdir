//! User scripts on events. Observe-only: they run in the background, their output goes to
//! the package log, and their exit codes never change what the engine does.
//!
//! Each matching hook runs as `sh -c <command>` with:
//! - env: `HOLSDIR_EVENT`, `HOLSDIR_PACKAGE_ID`, `HOLSDIR_PACKAGE_NAME`, `HOLSDIR_PACKAGE_DIR`,
//!   `HOLSDIR_EXTRACT_DIR`, `HOLSDIR_DOWNLOAD_DIR`, plus event-specific ones (e.g. `HOLSDIR_FILE_NAME`)
//! - stdin: the full event as JSON (`{"event": ..., "package": {...}, ...}`)
//! - cwd: the package directory if it exists, else the download directory

use std::process::Stdio;
use std::time::Duration;

use crate::model::{LogLevel, PackageView};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::engine::Inner;

/// Bytes of hook output kept in the log.
const MAX_OUTPUT: usize = 8 * 1024;

/// Starts all hooks subscribed to `event`. Returns immediately.
pub(crate) fn fire(
    e: &Inner,
    event: &'static str,
    package: Option<&PackageView>,
    extra: &[(&str, String)],
) {
    let settings = e.settings();
    let hooks: Vec<String> = settings
        .hooks
        .iter()
        .filter(|h| h.enabled && (h.event == "*" || h.event == event))
        .map(|h| h.command.clone())
        .collect();
    if hooks.is_empty() {
        return;
    }
    let dir = package.map(|p| e.package_dir(p));
    let mut env: Vec<(String, String)> = vec![
        ("HOLSDIR_EVENT".into(), event.into()),
        (
            "HOLSDIR_DOWNLOAD_DIR".into(),
            e.download_dir().display().to_string(),
        ),
    ];
    if let (Some(p), Some(d)) = (package, &dir) {
        env.push(("HOLSDIR_PACKAGE_ID".into(), p.id.clone()));
        env.push(("HOLSDIR_PACKAGE_NAME".into(), p.name.clone()));
        env.push(("HOLSDIR_PACKAGE_DIR".into(), d.display().to_string()));
        env.push((
            "HOLSDIR_EXTRACT_DIR".into(),
            e.extract_dir(p).display().to_string(),
        ));
    }
    let mut payload = json!({ "event": event, "package": package });
    for (k, v) in extra {
        env.push((format!("HOLSDIR_{}", k.to_ascii_uppercase()), v.clone()));
        payload[*k] = Value::String(v.clone());
    }
    let cwd = dir.unwrap_or_else(|| e.download_dir());
    let fallback_cwd = e.download_dir();
    let timeout = Duration::from_secs(settings.hook_timeout_secs);
    let package_id = package.map(|p| p.id.clone());
    let db = e.db.clone();
    let stdin = payload.to_string();

    for command in hooks {
        let (env, stdin, db, package_id) =
            (env.clone(), stdin.clone(), db.clone(), package_id.clone());
        let (cwd, fallback_cwd) = (cwd.clone(), fallback_cwd.clone());
        tokio::spawn(async move {
            // The package folder may be gone (organized, removed) since the event.
            let cwd = if cwd.is_dir() { cwd } else { fallback_cwd };
            let outcome = run(&command, &env, &cwd, &stdin, timeout).await;
            let (level, msg) = match outcome {
                Ok((0, out)) => (
                    LogLevel::Hook,
                    format!("{event}: `{command}` ok{}", fmt_output(&out)),
                ),
                Ok((code, out)) => (
                    LogLevel::Warn,
                    format!("{event}: `{command}` exited {code}{}", fmt_output(&out)),
                ),
                Err(err) => (LogLevel::Warn, format!("{event}: `{command}` {err}")),
            };
            tracing::debug!("hook {msg}");
            let _ = crate::db::log::add(&db, package_id.as_deref(), level, &msg).await;
        });
    }
}

fn fmt_output(out: &str) -> String {
    let out = out.trim();
    if out.is_empty() {
        String::new()
    } else {
        format!(": {out}")
    }
}

async fn run(
    command: &str,
    env: &[(String, String)],
    cwd: &std::path::Path,
    stdin: &str,
    timeout: Duration,
) -> Result<(i32, String), String> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(command)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("could not start: {e}"))?;
    if let Some(mut input) = child.stdin.take() {
        // A hook that ignores stdin closes the pipe early; that's fine.
        let _ = input.write_all(stdin.as_bytes()).await;
    }
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let collect = async {
        let (mut a, mut b) = (Vec::new(), Vec::new());
        let _ = tokio::join!(stdout.read_to_end(&mut a), stderr.read_to_end(&mut b));
        a.extend(b);
        a
    };
    match tokio::time::timeout(timeout, async { (collect.await, child.wait().await) }).await {
        Ok((out, status)) => {
            let code = status.map_err(|e| e.to_string())?.code().unwrap_or(-1);
            let out = String::from_utf8_lossy(&out[..out.len().min(MAX_OUTPUT)]).into_owned();
            Ok((code, out))
        }
        Err(_) => Err(format!("killed after {}s timeout", timeout.as_secs())),
    }
}
