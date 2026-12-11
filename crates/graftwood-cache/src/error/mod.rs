//! Crate-wide error and result types for the cache.

use std::net::SocketAddr;

/// Errors returned by the cache.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A listen address could not be bound.
    #[error("cannot listen on {addr}: {source}")]
    Bind {
        /// The address that was requested.
        addr: SocketAddr,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// A Unix socket could not be bound.
    #[error(transparent)]
    Socket(#[from] graftwood_listen::Error),
    /// A non-loopback TCP address was asked for without `--allow-remote-clients`.
    #[error(
        "{addr} is not a loopback address, and nothing identifies callers; pass --allow-remote-clients to listen for other machines anyway"
    )]
    RemoteClientsNotAllowed {
        /// The address that was requested.
        addr: SocketAddr,
    },
    /// The file holding the token for the upstream cannot be used: it is missing, empty, or
    /// readable by other users.
    #[error("upstream token file {}: {message}", path.display())]
    UpstreamToken {
        /// The file.
        path: std::path::PathBuf,
        /// What is wrong.
        message: String,
    },
    /// A listener failed while serving.
    #[error("cache stopped: {0}")]
    Serve(#[source] std::io::Error),
}

/// The cache's standard result type.
pub type Result<T> = std::result::Result<T, Error>;
