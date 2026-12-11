//! The HTTP surface: routes, the listener, and graceful shutdown.
//!
//! [`router`] is a plain [`axum::Router`] over a shared repository, so it can
//! be served by [`Server`] or embedded elsewhere. [`Server`] separates binding from serving so a caller —
//! a test, or the binary printing its address — learns the bound address
//! before the first request arrives, even when it asked for port 0.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};

use axum::middleware::from_fn_with_state;
use axum::routing::get;
use axum::{Json, Router};
use graftwood_core::{PROTOCOL_VERSION, Repository, ServerInfo};
use tokio::net::TcpListener;

use crate::auth::{self, Auth, Tokens};
use crate::shed::{self, Gate};
use crate::{Error, Listen, Result, ServerConfig, SharedRepository, api, serve};

/// Builds the server's HTTP routes over `repository`.
///
/// # Examples
///
/// ```
/// use std::sync::{Arc, RwLock};
/// use graftwood_core::Repository;
///
/// let app = graftwood_server::router(Arc::new(RwLock::new(Repository::new())));
/// # let _ = app;
/// ```
pub fn router(repository: SharedRepository) -> Router {
    let defaults = ServerConfig::default();
    router_with(
        repository,
        Gate::new(defaults.max_in_flight, defaults.max_queued),
        defaults.max_ref_page,
        Auth::open(),
    )
}

/// The routes behind a load-shedding gate. `/healthz` and `/v1/version` sit
/// outside it, so a busy server still answers a health check.
fn router_with(
    repository: SharedRepository,
    gate: Arc<Gate>,
    max_ref_page: u32,
    auth: Auth,
) -> Router {
    let api = api::routes()
        .with_state(api::App::new(repository, max_ref_page))
        .route_layer(from_fn_with_state(auth, auth::guard))
        .layer(from_fn_with_state(gate, shed::shed));
    Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/version", get(version))
        .merge(api)
}

async fn healthz() -> &'static str {
    "ok"
}

async fn version() -> Json<ServerInfo> {
    Json(ServerInfo::new(env!("CARGO_PKG_VERSION"), PROTOCOL_VERSION))
}

/// A bound, not-yet-serving server with its own repository: in memory, or
/// over the configured data directory.
#[derive(Debug)]
pub struct Server {
    listeners: Vec<serve::Bound>,
    local_addr: SocketAddr,
    sockets: Vec<std::path::PathBuf>,
    repository: SharedRepository,
    gate: Arc<Gate>,
    max_ref_page: u32,
    bounds: serve::Bounds,
    auth: Auth,
}

impl Server {
    /// Opens the repository, then binds the configured listen address. The
    /// repository comes first so that a data directory that cannot be opened
    /// stops the server before it listens, never leaving a server up that
    /// cannot keep what it is given.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DataDir`] when the data directory cannot be opened,
    /// and [`Error::Bind`] when the address cannot be bound.
    pub async fn bind(config: &ServerConfig) -> Result<Self> {
        // The tokens come first too: a file that cannot be used stops the server before it listens.
        let auth = match &config.tokens_file {
            Some(file) => Auth::closed(Tokens::open(file)?),
            None => Auth::open(),
        };
        let repository = match &config.data_dir {
            Some(path) => {
                graftwood_store::open_repository(path).map_err(|source| Error::DataDir {
                    path: path.clone(),
                    source,
                })?
            }
            None => Repository::new(),
        };
        let mut listeners = Vec::new();
        let mut local_addr = None;
        let mut sockets = Vec::new();
        for listen in &config.listen {
            match listen {
                Listen::Tcp(addr) => {
                    if !addr.ip().is_loopback()
                        && !config.allow_remote_clients
                        && config.tokens_file.is_none()
                    {
                        return Err(Error::RemoteClientsNotAllowed { addr: *addr });
                    }
                    let bind_error = |source| Error::Bind {
                        addr: *addr,
                        source,
                    };
                    let listener = TcpListener::bind(addr).await.map_err(bind_error)?;
                    local_addr.get_or_insert(listener.local_addr().map_err(bind_error)?);
                    listeners.push(serve::Bound::Tcp(listener));
                }
                Listen::Unix(path) => {
                    listeners.push(serve::Bound::Unix(graftwood_listen::bind(path)?));
                    sockets.push(path.clone());
                }
            }
        }
        Ok(Self {
            listeners,
            // A server listening only on sockets has no TCP address.
            local_addr: local_addr.unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 0))),
            sockets,
            repository: Arc::new(RwLock::new(repository)),
            gate: Gate::new(config.max_in_flight, config.max_queued),
            max_ref_page: config.max_ref_page,
            bounds: serve::Bounds {
                max_connections: config.max_connections,
                header_timeout: std::time::Duration::from_millis(config.header_timeout_ms),
            },
            auth,
        })
    }

    /// The address of the first TCP listener, with any port 0 resolved; `0.0.0.0:0`
    /// for a server that listens only on Unix sockets.
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// The Unix sockets the server listens on.
    #[must_use]
    pub fn sockets(&self) -> &[std::path::PathBuf] {
        &self.sockets
    }

    /// Serves [`router`] until `shutdown` resolves, then finishes in-flight
    /// requests and returns.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Serve`] when the listener fails.
    pub async fn serve(self, shutdown: impl Future<Output = ()> + Send + 'static) -> Result<()> {
        serve::run(
            self.listeners,
            router_with(self.repository, self.gate, self.max_ref_page, self.auth),
            self.bounds,
            shutdown,
        )
        .await
    }
}

/// Resolves on Ctrl-C, or on SIGTERM on Unix.
///
/// If a signal handler cannot be installed, that signal is ignored rather than
/// shutting the server down immediately.
pub async fn shutdown_signal() {
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

#[cfg(test)]
mod test;
