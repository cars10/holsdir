//! Bootstrap configuration: only what is needed before the database opens.
//! Everything else is a runtime setting stored in SQLite.
//!
//! Precedence: defaults < `HOLSDIR_*` env vars < command line flags.

use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{ArgAction, Parser};

// No doc comment here: clap would print it as the description in `holsdir --help`.
#[derive(Debug, Clone, Parser)]
pub struct Config {
    /// Listen address of the web UI and API
    #[arg(long, env = "HOLSDIR_BIND", default_value = "0.0.0.0:8080")]
    pub bind: SocketAddr,
    /// Folder for the database and the secret key
    #[arg(long, env = "HOLSDIR_DATA_DIR", default_value = "/holsdir/data")]
    pub data_dir: PathBuf,
    /// `false` serves only the API
    #[arg(long, env = "HOLSDIR_WEBUI_ENABLED", default_value_t = true, action = ArgAction::Set)]
    pub webui_enabled: bool,
    /// Click'n'Load listener for link sites; they post to 127.0.0.1:9666 in the browser
    #[arg(long, env = "HOLSDIR_CLICKNLOAD_ENABLED", default_value_t = true, action = ArgAction::Set)]
    pub clicknload_enabled: bool,
    // All container interfaces, so it can be published to the LAN; the protocol has no
    // authentication.
    /// Click'n'Load listen address
    #[arg(long, env = "HOLSDIR_CLICKNLOAD_BIND", default_value = "0.0.0.0:9666")]
    pub clicknload_bind: SocketAddr,
    /// Log filter, e.g. `info,holsdir=debug`
    #[arg(long, env = "HOLSDIR_LOG", default_value = "info")]
    pub log: String,
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn every_option_has_its_env_var() {
        for arg in Config::command().get_arguments() {
            let want = format!("HOLSDIR_{}", arg.get_id().as_str().to_uppercase());
            assert_eq!(arg.get_env().and_then(|e| e.to_str()), Some(want.as_str()));
        }
    }

    #[test]
    fn switches_take_a_value() {
        let c = Config::parse_from(["holsdir", "--webui-enabled", "false"]);
        assert!(!c.webui_enabled);
        assert!(c.clicknload_enabled);
    }
}
