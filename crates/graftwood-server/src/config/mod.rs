//! Server configuration, read from the command line and the environment.
//!
//! Every option has a flag and a `GRAFTWOOD_*` environment variable, so the
//! same binary runs unchanged from a shell, a container, or a service manager.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;

use clap::Parser;

/// The address the server listens on when none is configured.
///
/// Loopback only: exposing a server beyond the machine is a deliberate choice
/// made with `--listen`, never a default.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:7878";

/// Where to listen: a TCP address, or `unix:` and the path of a socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listen {
    /// A TCP address. Port 0 picks a free port.
    Tcp(SocketAddr),
    /// A Unix socket, created mode `0600` in a directory only its user can enter.
    Unix(PathBuf),
}

impl FromStr for Listen {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        match text.strip_prefix("unix:") {
            Some("") => Err("a unix: address needs a path".to_owned()),
            Some(path) => Ok(Self::Unix(PathBuf::from(path))),
            None => text
                .parse()
                .map(Self::Tcp)
                .map_err(|_| format!("{text} is neither a socket address nor unix:PATH")),
        }
    }
}

impl fmt::Display for Listen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp(addr) => write!(f, "{addr}"),
            Self::Unix(path) => write!(f, "unix:{}", path.display()),
        }
    }
}

/// How the server is configured.
#[derive(Debug, Clone, PartialEq, Eq, Parser)]
#[command(
    name = "graftwood-server",
    version,
    about = "Serve the Graftwood API over HTTP"
)]
#[non_exhaustive]
pub struct ServerConfig {
    /// Where to listen: a TCP address (port 0 picks a free port) or `unix:PATH`.
    /// Give it more than once to listen in several places at once.
    #[arg(long, env = "GRAFTWOOD_LISTEN", default_value = DEFAULT_LISTEN, value_delimiter = ',')]
    pub listen: Vec<Listen>,

    /// Listen on a TCP address that is not loopback. Nothing yet identifies callers
    /// and the connection is not encrypted, so without this flag such an address is
    /// refused. Put TLS and authentication in front of the server before using it.
    #[arg(long)]
    pub allow_remote_clients: bool,

    /// Directory to keep the repository in. The server creates it if it is
    /// missing or empty, and refuses a directory it did not create. Without
    /// it the repository is in memory, and a restart starts empty.
    #[arg(long, env = "GRAFTWOOD_DATA_DIR")]
    pub data_dir: Option<PathBuf>,

    /// The most requests served at once. Past it, requests wait in the queue.
    #[arg(long, env = "GRAFTWOOD_MAX_IN_FLIGHT", default_value_t = 256)]
    pub max_in_flight: usize,

    /// The most requests waiting for a slot. A request that cannot be queued is
    /// answered `Unavailable` and has done nothing.
    #[arg(long, env = "GRAFTWOOD_MAX_QUEUED", default_value_t = 64)]
    pub max_queued: usize,

    /// The most open connections. A client that opens more waits to be accepted.
    #[arg(long, env = "GRAFTWOOD_MAX_CONNECTIONS", default_value_t = 1024)]
    pub max_connections: usize,

    /// How long, in milliseconds, a connection has to send a request's headers
    /// before it is closed.
    #[arg(long, env = "GRAFTWOOD_HEADER_TIMEOUT_MS", default_value_t = 10_000)]
    pub header_timeout_ms: u64,
}

impl ServerConfig {
    /// Builds a configuration that listens on `listen`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use graftwood_server::ServerConfig;
    /// let config = ServerConfig::new("127.0.0.1:0".parse().unwrap());
    /// assert_eq!(config.listen, vec![graftwood_server::Listen::Tcp("127.0.0.1:0".parse().unwrap())]);
    /// ```
    #[must_use]
    pub fn new(listen: SocketAddr) -> Self {
        Self {
            listen: vec![Listen::Tcp(listen)],
            allow_remote_clients: false,
            data_dir: None,
            max_in_flight: 256,
            max_queued: 64,
            max_connections: 1024,
            header_timeout_ms: 10_000,
        }
    }

    /// The same configuration, serving at most `in_flight` requests at once and
    /// queueing at most `queued` more.
    #[must_use]
    pub fn with_request_bounds(mut self, in_flight: usize, queued: usize) -> Self {
        self.max_in_flight = in_flight;
        self.max_queued = queued;
        self
    }

    /// The same configuration, keeping the repository in `data_dir`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use graftwood_server::ServerConfig;
    /// let config = ServerConfig::default().with_data_dir("/var/lib/graftwood");
    /// assert_eq!(config.data_dir.as_deref(), Some(std::path::Path::new("/var/lib/graftwood")));
    /// ```
    #[must_use]
    pub fn with_data_dir(mut self, data_dir: impl Into<PathBuf>) -> Self {
        self.data_dir = Some(data_dir.into());
        self
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self::new(SocketAddr::from(([127, 0, 0, 1], 7878)))
    }
}

#[cfg(test)]
mod test;
