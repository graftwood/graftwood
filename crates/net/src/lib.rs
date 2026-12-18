//! The network transport (task 3.19, `docs/wire.md`), shared by every tier
//! (task 6.1, ADR 0042).
//!
//! [`serve`] accepts connections on TCP and unix sockets, speaks the wire
//! protocol on each, and runs requests on the blocking thread pool, since the
//! server's operations (and the stores under them) are synchronous.
//!
//! Every connection is bounded: by the frame size limit, by timeouts for the
//! handshake, for sitting idle, and for a read that stalls partway through a
//! frame, and by a cap on how many connections exist. A connection over the
//! cap is told so and closed. Shutdown stops accepting, lets requests already
//! running finish and be answered, then closes everything.

mod auth;
mod conn;
pub mod frames;
pub mod health;
pub mod limiter;
pub mod metrics;
pub mod tls;

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use graftwood_core::MAX_BLOB_SIZE;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, UnixListener};
use tokio::sync::{Semaphore, watch};

pub use auth::{
    AllowAll, AuthError, Authenticator, Identity, Kind, NewToken, StaticToken, TOKEN_PREFIX,
    TokenAuth, authenticator, issue, issue_to_file, unix_now,
};
pub use tls::TlsAcceptor;

/// What answers requests. The server, the cache and the daemon each provide
/// one, and all three are served by this same transport, so they speak the
/// same protocol with the same limits, handshake and shutdown behaviour.
///
/// `handle` runs on the blocking thread pool, so it may block on storage or on
/// an upstream tier.
pub trait Handler: Send + Sync + 'static {
    fn handle(&self, request: graftwood_proto::wire::Request) -> graftwood_proto::wire::Reply;

    /// Handle a request made by an authenticated caller. The transport always
    /// calls this one. A handler that does not care who is asking leaves the
    /// default, which ignores the identity.
    fn handle_as(
        &self,
        who: &Identity,
        request: graftwood_proto::wire::Request,
    ) -> graftwood_proto::wire::Reply {
        let _ = who;
        self.handle(request)
    }
}

/// A byte stream a connection runs over: TCP, a unix socket, or either inside
/// TLS.
pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Stream for T {}

/// Limits and timeouts for connections.
#[derive(Clone, Debug)]
pub struct NetConfig {
    /// Largest frame accepted. The default holds the largest blob (ADR 0010)
    /// plus the message around it.
    pub max_frame: usize,
    /// How long a new connection has to complete the handshake.
    pub handshake_timeout: Duration,
    /// How long a connection may sit between requests before it is closed.
    pub idle_timeout: Duration,
    /// How long a single read may take once a frame has started.
    pub stall_timeout: Duration,
    /// Most connections at once.
    pub max_connections: usize,
    /// After shutdown starts, how long to wait for connections to finish.
    pub shutdown_grace: Duration,
    /// A request that takes longer than this is logged as slow and counted.
    /// Long polls are exempt.
    pub slow_request: Duration,
    /// The name sent in the server hello.
    pub server_name: String,
    /// What the transport measures. Keep a clone to render it.
    pub metrics: Arc<metrics::Metrics>,
    /// Rate limits and quotas per caller (no limits by default).
    pub limiter: Arc<limiter::Limiter>,
}

impl Default for NetConfig {
    fn default() -> Self {
        Self {
            max_frame: MAX_BLOB_SIZE as usize + (1 << 20),
            handshake_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(300),
            stall_timeout: Duration::from_secs(60),
            max_connections: 1024,
            shutdown_grace: Duration::from_secs(30),
            slow_request: Duration::from_secs(1),
            metrics: Arc::default(),
            limiter: Arc::default(),
            server_name: format!("graftwood-server {}", env!("CARGO_PKG_VERSION")),
        }
    }
}

/// Where to listen.
pub enum Listener {
    Tcp {
        listener: TcpListener,
        /// When set, every connection must complete a TLS handshake first.
        tls: Option<TlsAcceptor>,
    },
    Unix {
        listener: UnixListener,
        path: PathBuf,
    },
}

impl Listener {
    /// Listen on a TCP address. Use port 0 to let the system choose.
    pub async fn tcp(addr: impl tokio::net::ToSocketAddrs) -> io::Result<Self> {
        Ok(Self::Tcp {
            listener: TcpListener::bind(addr).await?,
            tls: None,
        })
    }

    /// Require TLS on a TCP listener. Unix sockets are local and owner-only,
    /// so they stay plain.
    pub fn with_tls(self, acceptor: TlsAcceptor) -> Self {
        match self {
            Self::Tcp { listener, .. } => Self::Tcp {
                listener,
                tls: Some(acceptor),
            },
            other => other,
        }
    }

    /// Listen on a unix socket. A leftover socket file from a previous run is
    /// replaced, but any other kind of file at the path is an error. The
    /// socket is created owner-only, and the file is removed when serving
    /// ends.
    pub fn unix(path: impl AsRef<Path>) -> io::Result<Self> {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        let path = path.as_ref().to_owned();
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if meta.file_type().is_socket() {
                std::fs::remove_file(&path)?;
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} exists and is not a socket", path.display()),
                ));
            }
        }
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self::Unix { listener, path })
    }

    /// The TCP address being listened on, if this is a TCP listener.
    pub fn local_addr(&self) -> Option<SocketAddr> {
        match self {
            Self::Tcp { listener, .. } => listener.local_addr().ok(),
            Self::Unix { .. } => None,
        }
    }

    async fn accept(&self) -> io::Result<(Box<dyn Stream>, String, Option<TlsAcceptor>)> {
        match self {
            Self::Tcp { listener, tls } => {
                let (stream, peer) = listener.accept().await?;
                // Requests and replies are small and latency matters.
                let _ = stream.set_nodelay(true);
                Ok((Box::new(stream), peer.to_string(), tls.clone()))
            }
            Self::Unix { listener, .. } => {
                let (stream, _) = listener.accept().await?;
                Ok((Box::new(stream), "unix socket".to_owned(), None))
            }
        }
    }
}

/// What serving did, reported when it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServeSummary {
    pub accepted: u64,
    /// Connections turned away because the server was at capacity.
    pub rejected: u64,
    /// Whether every connection had finished when the grace period ended.
    pub drained: bool,
}

/// Everything a connection needs, shared across them.
pub(crate) struct Context<H> {
    pub handler: Arc<H>,
    pub config: NetConfig,
    pub auth: Arc<dyn Authenticator>,
    pub shutdown: watch::Receiver<bool>,
    pub accepted: AtomicU64,
    pub rejected: AtomicU64,
}

/// Serve the wire protocol on `listeners` until `shutdown` completes.
pub async fn serve<H>(
    listeners: Vec<Listener>,
    handler: Arc<H>,
    config: NetConfig,
    auth: Arc<dyn Authenticator>,
    shutdown: impl Future<Output = ()>,
) -> ServeSummary
where
    H: Handler,
{
    let (stop_tx, stop_rx) = watch::channel(false);
    let slots = Arc::new(Semaphore::new(config.max_connections));
    let grace = config.shutdown_grace;
    let max_connections = u32::try_from(config.max_connections).unwrap_or(u32::MAX);
    let ctx = Arc::new(Context {
        handler,
        config,
        auth,
        shutdown: stop_rx,
        accepted: AtomicU64::new(0),
        rejected: AtomicU64::new(0),
    });

    let socket_paths: Vec<PathBuf> = listeners
        .iter()
        .filter_map(|l| match l {
            Listener::Unix { path, .. } => Some(path.clone()),
            Listener::Tcp { .. } => None,
        })
        .collect();

    let mut accepting = Vec::new();
    for listener in listeners {
        accepting.push(tokio::spawn(accept_loop(
            listener,
            Arc::clone(&ctx),
            Arc::clone(&slots),
        )));
    }

    shutdown.await;
    tracing::info!("shutting down");
    let _ = stop_tx.send(true);
    for task in accepting {
        let _ = task.await;
    }
    // Every connection holds one slot, so holding all of them means none is
    // left. Requests already running are allowed to finish.
    let drained = tokio::time::timeout(grace, slots.acquire_many(max_connections))
        .await
        .is_ok();
    if !drained {
        tracing::warn!("connections were still open when the grace period ended");
    }
    for path in socket_paths {
        let _ = std::fs::remove_file(path);
    }
    ServeSummary {
        accepted: ctx.accepted.load(Ordering::Relaxed),
        rejected: ctx.rejected.load(Ordering::Relaxed),
        drained,
    }
}

async fn accept_loop<H>(listener: Listener, ctx: Arc<Context<H>>, slots: Arc<Semaphore>)
where
    H: Handler,
{
    let mut stop = ctx.shutdown.clone();
    loop {
        let accepted = tokio::select! {
            result = listener.accept() => result,
            _ = stop.changed() => return,
        };
        let (stream, peer, tls) = match accepted {
            Ok(accepted) => accepted,
            Err(err) => {
                // Running out of file descriptors, or a peer that vanished
                // during the accept. Neither should stop the server.
                tracing::warn!("accept failed: {err}");
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        match Arc::clone(&slots).try_acquire_owned() {
            Ok(slot) => {
                ctx.accepted.fetch_add(1, Ordering::Relaxed);
                let ctx = Arc::clone(&ctx);
                tokio::spawn(async move {
                    conn::run(stream, peer, tls, ctx).await;
                    drop(slot);
                });
            }
            Err(_) => {
                ctx.rejected.fetch_add(1, Ordering::Relaxed);
                let ctx = Arc::clone(&ctx);
                tokio::spawn(conn::reject_busy(stream, peer, tls.is_some(), ctx));
            }
        }
    }
}
