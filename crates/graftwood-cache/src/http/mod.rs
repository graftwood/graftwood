//! The cache's HTTP surface: one object route, a health check, and a refusal of
//! everything else.
//!
//! A cache answers `POST /v1/objects` and nothing that could carry a credential or mutable
//! data: every other route is a `404`, so a daemon that sent one by mistake learns at once,
//! and a compromised cache never holds a request it should not see.

use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use graftwood::{ServerClient, Tls};
use graftwood_core::{ErrorBody, FetchObjects};
use graftwood_listen::Listen;
use graftwood_tier::{Bound, Objects};
use tokio::net::{TcpListener, UnixListener};

use crate::store::Generations;
use crate::{CacheConfig, Error, Result};

/// What the routes share.
#[derive(Debug)]
struct Tier {
    objects: Arc<Objects>,
    bound: Bound,
    upstream: ServerClient,
}

/// The cache's routes over `upstream`, holding about `max_bytes` in memory.
fn router(tier: Arc<Tier>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/objects", post(objects))
        .fallback(not_served)
        .with_state(tier)
}

async fn objects(State(tier): State<Arc<Tier>>, Json(request): Json<FetchObjects>) -> Response {
    graftwood_tier::serve_objects(&tier.objects, &tier.bound, &tier.upstream, request.ids).await
}

/// Every route but the object one: refused, with nothing read or forwarded.
async fn not_served() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(ErrorBody::new(
            "NotFound",
            "a cache serves object reads only (POST /v1/objects)",
        )),
    )
        .into_response()
}

#[derive(Debug)]
enum Bound2 {
    Tcp(TcpListener),
    Unix(UnixListener),
}

/// A bound, not-yet-serving cache.
#[derive(Debug)]
pub struct Cache {
    listeners: Vec<Bound2>,
    local_addr: SocketAddr,
    sockets: Vec<PathBuf>,
    tier: Arc<Tier>,
}

impl Cache {
    /// Binds every listen address and builds the cache's memory and upstream client.
    ///
    /// # Errors
    ///
    /// Returns [`Error::RemoteClientsNotAllowed`] for a non-loopback TCP address without
    /// `--allow-remote-clients`, [`Error::Bind`] when an address cannot be bound, and
    /// [`Error::Socket`] when a Unix socket cannot be.
    pub async fn bind(config: &CacheConfig) -> Result<Self> {
        let mut listeners = Vec::new();
        let mut local_addr = None;
        let mut sockets = Vec::new();
        for listen in &config.listen {
            match listen {
                Listen::Tcp(addr) => {
                    if !addr.ip().is_loopback() && !config.allow_remote_clients {
                        return Err(Error::RemoteClientsNotAllowed { addr: *addr });
                    }
                    let bind_error = |source| Error::Bind {
                        addr: *addr,
                        source,
                    };
                    let listener = TcpListener::bind(addr).await.map_err(bind_error)?;
                    local_addr.get_or_insert(listener.local_addr().map_err(bind_error)?);
                    listeners.push(Bound2::Tcp(listener));
                }
                Listen::Unix(path) => {
                    listeners.push(Bound2::Unix(graftwood_listen::bind(path)?));
                    sockets.push(path.clone());
                }
            }
        }
        let mut upstream = ServerClient::new(&config.upstream).with_tls(&Tls::new(
            config.ca_file.clone(),
            config.allow_insecure_http,
        ));
        if let Some(path) = &config.upstream_token_file {
            upstream = upstream.with_token(&read_token(path)?);
        }
        Ok(Self {
            listeners,
            local_addr: local_addr.unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 0))),
            sockets,
            tier: Arc::new(Tier {
                objects: Arc::new(Objects::new(Generations::new(config.max_bytes))),
                bound: Bound::new(config.upstream_concurrency, config.upstream_queue),
                upstream,
            }),
        })
    }

    /// The first TCP listener's address, with port 0 resolved.
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// The Unix sockets the cache listens on.
    #[must_use]
    pub fn sockets(&self) -> &[PathBuf] {
        &self.sockets
    }

    /// Serves until `shutdown` resolves.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Serve`] when a listener fails.
    pub async fn serve(self, shutdown: impl Future<Output = ()> + Send + 'static) -> Result<()> {
        let app = router(self.tier);
        let (stop, stopped) = tokio::sync::watch::channel(false);
        tokio::spawn(async move {
            shutdown.await;
            let _ = stop.send(true);
        });
        let mut loops = tokio::task::JoinSet::new();
        for listener in self.listeners {
            let app = app.clone();
            let mut stopped = stopped.clone();
            let wait = async move {
                let _ = stopped.wait_for(|stop| *stop).await;
            };
            loops.spawn(async move {
                match listener {
                    Bound2::Tcp(listener) => {
                        axum::serve(listener, app)
                            .with_graceful_shutdown(wait)
                            .await
                    }
                    Bound2::Unix(listener) => {
                        axum::serve(listener, app)
                            .with_graceful_shutdown(wait)
                            .await
                    }
                }
            });
        }
        let mut result = Ok(());
        while let Some(done) = loops.join_next().await {
            if let Ok(Err(error)) = done {
                result = Err(Error::Serve(error));
            }
        }
        result
    }
}

/// Resolves on Ctrl-C, or on SIGTERM.
pub async fn shutdown_signal() {
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

/// Reads the token the cache sends to its upstream, refusing a file other users can read.
fn read_token(path: &std::path::Path) -> Result<String> {
    let fail = |message: String| Error::UpstreamToken {
        path: path.to_owned(),
        message,
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .map_err(|error| fail(error.to_string()))?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            return Err(fail(format!(
                "mode {:o} lets other users read it; run chmod 600",
                mode & 0o777
            )));
        }
    }
    let text = std::fs::read_to_string(path).map_err(|error| fail(error.to_string()))?;
    let token = text.trim();
    if token.is_empty() {
        return Err(fail("it holds no token".to_owned()));
    }
    Ok(token.to_owned())
}
