//! Bootstrap configuration: only what is needed before the database opens.
//! Everything else is a runtime setting stored in SQLite.
//!
//! Precedence: defaults < `config.toml` (path from `HOLSDIR_CONFIG`) < `HOLSDIR_*` env vars.

use std::net::SocketAddr;
use std::path::PathBuf;

use figment::Figment;
use figment::providers::{Env, Format, Serialized, Toml};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Toggle {
    Enabled,
    Disabled,
}

impl Toggle {
    pub fn is_enabled(self) -> bool {
        self == Toggle::Enabled
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub bind: SocketAddr,
    pub data_dir: PathBuf,
    pub webui: Toggle,
    pub auth: Toggle,
    /// Click'n'Load listener for link sites; they post to 127.0.0.1:9666 in the browser.
    pub clicknload: Toggle,
    pub clicknload_bind: SocketAddr,
    pub update_channel: String,
    pub log: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: ([0, 0, 0, 0], 8080).into(),
            data_dir: "./data".into(),
            webui: Toggle::Enabled,
            auth: Toggle::Enabled,
            clicknload: Toggle::Enabled,
            // Loopback only: the protocol has no authentication.
            clicknload_bind: ([127, 0, 0, 1], 9666).into(),
            update_channel: "off".into(),
            log: "info".into(),
        }
    }
}

impl Config {
    pub fn load() -> Result<Self, Box<figment::Error>> {
        let path = std::env::var("HOLSDIR_CONFIG").unwrap_or_else(|_| "config.toml".into());
        Ok(Self::figment(&path).extract()?)
    }

    fn figment(toml_path: &str) -> Figment {
        Figment::from(Serialized::defaults(Config::default()))
            .merge(Toml::file(toml_path))
            .merge(Env::prefixed("HOLSDIR_"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::result_large_err)] // Jail's closure signature is fixed by figment.
    fn env_overrides_toml_and_defaults() {
        figment::Jail::expect_with(|jail| {
            jail.create_file("c.toml", "log = \"debug\"\nwebui = \"disabled\"")?;
            jail.set_env("HOLSDIR_LOG", "trace");
            let c: Config = Config::figment("c.toml").extract()?;
            assert_eq!(c.log, "trace");
            assert_eq!(c.webui, Toggle::Disabled);
            assert_eq!(c.auth, Toggle::Enabled);
            Ok(())
        });
    }
}
