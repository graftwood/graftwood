//! The `graftwood-server` process (task 3.20, ADR 0022).

pub mod config;
pub mod health;
mod run;

pub use config::{Config, ConfigError, Secrets};
pub use run::main;
