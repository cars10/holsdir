pub mod config;

pub use config::{Config, Toggle};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
