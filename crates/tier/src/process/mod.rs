//! A cache or daemon as a process (ADR 0043).

pub mod config;
mod run;

pub use config::{Config, ConfigError, Secrets};
pub use run::main;
