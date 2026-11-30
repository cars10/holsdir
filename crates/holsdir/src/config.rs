//! Bootstrap configuration: only what is needed before the database opens.
//! Everything else is a runtime setting stored in SQLite.
//!
//! Precedence: defaults < `HOLSDIR_*` env vars.

use std::net::SocketAddr;
use std::path::PathBuf;

use figment::Figment;
use figment::providers::{Env, Serialized};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub bind: SocketAddr,
    pub data_dir: PathBuf,
    pub webui_enabled: bool,
    /// Click'n'Load listener for link sites; they post to 127.0.0.1:9666 in the browser.
    pub clicknload_enabled: bool,
    pub clicknload_bind: SocketAddr,
    pub log: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: ([0, 0, 0, 0], 8080).into(),
            data_dir: "/holsdir/data".into(),
            webui_enabled: true,
            clicknload_enabled: true,
            // All container interfaces, so it can be published to the LAN; the protocol has no
            // authentication.
            clicknload_bind: ([0, 0, 0, 0], 9666).into(),
            log: "info".into(),
        }
    }
}

impl Config {
    pub fn load() -> Result<Self, Box<figment::Error>> {
        Ok(Self::figment().extract()?)
    }

    fn figment() -> Figment {
        Figment::from(Serialized::defaults(Config::default())).merge(Env::prefixed("HOLSDIR_"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::result_large_err)] // Jail's closure signature is fixed by figment.
    fn env_overrides_defaults() {
        figment::Jail::expect_with(|jail| {
            jail.set_env("HOLSDIR_LOG", "trace");
            jail.set_env("HOLSDIR_WEBUI_ENABLED", "false");
            let c: Config = Config::figment().extract()?;
            assert_eq!(c.log, "trace");
            assert!(!c.webui_enabled);
            assert!(c.clicknload_enabled);
            Ok(())
        });
    }
}
