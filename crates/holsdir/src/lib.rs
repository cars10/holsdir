pub mod api;
pub mod config;
pub mod db;
pub mod engine;
pub mod events;
pub mod model;
pub mod settings;

pub use config::{Config, Toggle};
pub use settings::Settings;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A new entity id: UUIDv7, so ids sort roughly by creation time.
pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}
