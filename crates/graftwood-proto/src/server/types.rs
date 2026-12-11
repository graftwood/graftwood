//! Definitions for server identification.

use serde::{Deserialize, Serialize};

/// What a server says about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ServerInfo {
    /// The server's package version.
    pub server_version: String,
    /// The protocol version it speaks, as `(major, minor)`; a JSON array.
    pub protocol_version: (u32, u32),
}

impl ServerInfo {
    /// Builds the description.
    #[must_use]
    pub fn new(server_version: impl Into<String>, protocol_version: (u32, u32)) -> Self {
        Self {
            server_version: server_version.into(),
            protocol_version,
        }
    }
}
