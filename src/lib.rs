//! Shared local state and connection handling for the Crimson desktop app and its stdio server.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub mod bridge;
pub mod connection;
pub mod mcp;
pub mod profiles;
pub mod runtime;
pub mod settings;
pub mod setup;
pub mod sound;
pub mod web;
