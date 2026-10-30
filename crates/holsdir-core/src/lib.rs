pub mod config;
pub mod events;
pub mod model;
pub mod settings;

pub use config::{Config, Toggle};
pub use settings::Settings;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
