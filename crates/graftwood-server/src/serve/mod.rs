//! The accept loops: connections bounded, headers on a deadline, sockets private.
//!
//! `axum::serve` accepts without limit and waits forever for a request's headers, so a
//! client that opens many slow connections can hold every file descriptor and never reach
//! the request bound that sheds load. These loops take a permit before they accept, so at
//! most `max_connections` are open across every listener (the rest wait in the kernel's
//! queue), and give each connection `header_timeout` to send a request's headers. A
//! connection on a Unix socket is accepted only from the user running the server, whatever
//! the directory's permissions said when the socket was made.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, UnixListener};
use tokio::sync::{Semaphore, watch};

use crate::{Error, Result};

/// How long to wait for open connections to finish once shutdown is asked for.
const GRACE: Duration = Duration::from_secs(10);

/// What bounds the accept loops.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bounds {
    /// Open connections, across every listener.
    pub(crate) max_connections: usize,
    /// How long a connection has to send a request's headers.
    pub(crate) header_timeout: Duration,
}

/// A bound listener.
#[derive(Debug)]
pub(crate) enum Bound {
    /// A TCP listener.
    Tcp(TcpListener),
    /// A Unix socket.
    Unix(UnixListener),
}

/// Serves `app` on every listener until `shutdown` resolves, then lets open connections
/// finish for a short grace period.
pub(crate) async fn run(
    listeners: Vec<Bound>,
    app: Router,
    bounds: Bounds,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let permits = Arc::new(Semaphore::new(bounds.max_connections.max(1)));
    let graceful = Arc::new(GracefulShutdown::new());
    let (stop, stopped) = watch::channel(false);
    tokio::spawn(async move {
        shutdown.await;
        let _ = stop.send(true);
    });
    let mut loops = tokio::task::JoinSet::new();
    for listener in listeners {
        let (app, permits, graceful, stopped) = (
            app.clone(),
            Arc::clone(&permits),
            Arc::clone(&graceful),
            stopped.clone(),
        );
        loops.spawn(async move {
            match listener {
                Bound::Tcp(listener) => {
                    accept_loop(
                        || async { listener.accept().await.map(|(stream, _)| stream) },
                        |_| true,
                        app,
                        bounds,
                        permits,
                        graceful,
                        stopped,
                    )
                    .await
                }
                Bound::Unix(listener) => {
                    accept_loop(
                        || async { listener.accept().await.map(|(stream, _)| stream) },
                        |stream: &tokio::net::UnixStream| {
                            graftwood_listen::is_same_user(stream).unwrap_or(false)
                        },
                        app,
                        bounds,
                        permits,
                        graceful,
                        stopped,
                    )
                    .await
                }
            }
        });
    }
    let mut result = Ok(());
    while let Some(done) = loops.join_next().await {
        if let Ok(Err(error)) = done {
            result = Err(error);
        }
    }
    if let Ok(graceful) = Arc::try_unwrap(graceful) {
        let _ = tokio::time::timeout(GRACE, graceful.shutdown()).await;
    }
    result
}

/// Accepts from one listener until shutdown, serving each connection that `trusted`
/// admits.
async fn accept_loop<S, A, Fut>(
    accept: A,
    trusted: impl Fn(&S) -> bool,
    app: Router,
    bounds: Bounds,
    permits: Arc<Semaphore>,
    graceful: Arc<GracefulShutdown>,
    mut stopped: watch::Receiver<bool>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    A: Fn() -> Fut,
    Fut: Future<Output = std::io::Result<S>>,
{
    loop {
        let permit = tokio::select! {
            _ = stopped.wait_for(|stop| *stop) => return Ok(()),
            permit = Arc::clone(&permits).acquire_owned() => match permit {
                Ok(permit) => permit,
                Err(_) => return Ok(()),
            },
        };
        let stream = tokio::select! {
            _ = stopped.wait_for(|stop| *stop) => return Ok(()),
            accepted = accept() => accepted.map_err(Error::Serve)?,
        };
        if !trusted(&stream) {
            // Another user's connection: closed without a word, its permit returned.
            continue;
        }
        let service = TowerToHyperService::new(app.clone());
        let connection = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(bounds.header_timeout)
            .serve_connection(TokioIo::new(stream), service);
        let connection = graceful.watch(connection);
        tokio::spawn(async move {
            // The connection ends with its client, an error, or shutdown.
            let _ = connection.await;
            drop(permit);
        });
    }
}

#[cfg(test)]
mod test;
