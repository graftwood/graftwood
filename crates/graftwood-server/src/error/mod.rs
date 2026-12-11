//! Crate-wide error and result types for the server.

use std::net::SocketAddr;
use std::path::PathBuf;

/// Errors returned by the server.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The listen address could not be bound, usually because it is in use or
    /// not local to this machine.
    #[error("cannot listen on {addr}: {source}")]
    Bind {
        /// The address that was requested.
        addr: SocketAddr,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// A Unix socket could not be bound: its directory is not the user's alone, a
    /// live process holds it, or the bind failed.
    #[error(transparent)]
    Socket(#[from] graftwood_listen::Error),
    /// A non-loopback TCP address was asked for without `--allow-remote-clients`:
    /// nothing identifies callers yet, so the server will not listen for other machines
    /// unless told so.
    #[error(
        "{addr} is not a loopback address, and nothing yet identifies callers; pass --tokens-file to require tokens, or --allow-remote-clients to listen for other machines anyway"
    )]
    RemoteClientsNotAllowed {
        /// The address that was requested.
        addr: SocketAddr,
    },
    /// The data directory could not be opened: it is held by another process,
    /// is not a Graftwood data directory, is damaged, or cannot be read.
    #[error("cannot open the data directory {}: {source}", path.display())]
    DataDir {
        /// The directory that was requested.
        path: PathBuf,
        /// Why it could not be opened.
        #[source]
        source: graftwood_core::Error,
    },
    /// The tokens file cannot be used: it is missing, unreadable, readable by other users, malformed,
    /// or a `tokens` command was given something invalid.
    #[error("tokens file {}: {message}", path.display())]
    Tokens {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
    /// The listener failed while serving.
    #[error("server stopped: {0}")]
    Serve(#[source] std::io::Error),
}

/// The server's standard result type.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod test;
