//! The cache's configuration, from the command line and the environment.

use std::path::PathBuf;

use clap::Parser;
use graftwood_listen::Listen;

/// Where the cache listens when nothing says otherwise: loopback only.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:7879";

/// How the cache is configured.
#[derive(Debug, Clone, PartialEq, Eq, Parser)]
#[command(
    name = "graftwood-cache",
    version,
    about = "A regional, read-through cache of immutable Graftwood objects"
)]
#[non_exhaustive]
pub struct CacheConfig {
    /// Where to listen: a TCP address or `unix:PATH`. Give it more than once.
    #[arg(long, env = "GRAFTWOOD_LISTEN", default_value = DEFAULT_LISTEN, value_delimiter = ',')]
    pub listen: Vec<Listen>,

    /// Listen on a TCP address that is not loopback. Nothing identifies callers and the
    /// connection is not encrypted, so without this flag such an address is refused.
    #[arg(long)]
    pub allow_remote_clients: bool,

    /// The server to fetch from. Always the server, never another cache.
    #[arg(long, env = "GRAFTWOOD_SERVER", default_value = graftwood::DEFAULT_SERVER)]
    pub upstream: String,

    /// About how many bytes of objects to keep in memory.
    #[arg(long, env = "GRAFTWOOD_MAX_BYTES", default_value_t = 1 << 30)]
    pub max_bytes: u64,

    /// The most requests in flight to the server at once.
    #[arg(long, env = "GRAFTWOOD_UPSTREAM_CONCURRENCY", default_value_t = 16)]
    pub upstream_concurrency: usize,

    /// The most requests that may wait for a slot. A request that finds the queue full is
    /// answered `Unavailable`.
    #[arg(long, env = "GRAFTWOOD_UPSTREAM_QUEUE", default_value_t = 64)]
    pub upstream_queue: usize,

    /// A PEM file of the certificates to trust for an `https://` upstream, in place of the
    /// built-in roots.
    #[arg(long, env = "GRAFTWOOD_CA_FILE")]
    pub ca_file: Option<PathBuf>,

    /// Allow a plain `http://` upstream on a host that is not this machine.
    #[arg(long)]
    pub allow_insecure_http: bool,

    /// A file holding a token with the `read` scope, which the cache sends to its upstream and to
    /// nothing else. Needed when the server requires tokens. The cache serves its own clients
    /// without a token: it is inside the trust boundary, so run it where only your clients reach.
    #[arg(long, env = "GRAFTWOOD_CACHE_UPSTREAM_TOKEN_FILE")]
    pub upstream_token_file: Option<PathBuf>,
}

impl CacheConfig {
    /// A configuration that listens on `listen` and fetches from `upstream`.
    #[must_use]
    pub fn new(listen: Listen, upstream: impl Into<String>) -> Self {
        Self {
            listen: vec![listen],
            allow_remote_clients: false,
            upstream: upstream.into(),
            max_bytes: 1 << 30,
            upstream_concurrency: 16,
            upstream_queue: 64,
            ca_file: None,
            allow_insecure_http: false,
            upstream_token_file: None,
        }
    }
}

#[cfg(test)]
mod test;
