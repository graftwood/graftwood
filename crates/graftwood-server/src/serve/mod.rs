//! The accept loop: connections bounded, headers on a deadline.
//!
//! `axum::serve` accepts without limit and waits forever for a request's headers,
//! so a client that opens many slow connections can hold every file descriptor and
//! never reach the request bound that sheds load. This loop takes a permit before
//! it accepts, so at most `max_connections` are open (the rest wait in the
//! kernel's queue), and gives each connection `header_timeout` to send a request's
//! headers.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

use crate::{Error, Result};

/// How long to wait for open connections to finish once shutdown is asked for.
const GRACE: Duration = Duration::from_secs(10);

/// What bounds the accept loop.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bounds {
    /// Open connections.
    pub(crate) max_connections: usize,
    /// How long a connection has to send a request's headers.
    pub(crate) header_timeout: Duration,
}

/// Serves `app` on `listener` until `shutdown` resolves, then lets open
/// connections finish for a short grace period.
pub(crate) async fn run(
    listener: TcpListener,
    app: Router,
    bounds: Bounds,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let permits = Arc::new(Semaphore::new(bounds.max_connections.max(1)));
    let graceful = GracefulShutdown::new();
    let mut shutdown = Box::pin(shutdown);
    loop {
        let permit = tokio::select! {
            () = &mut shutdown => break,
            permit = Arc::clone(&permits).acquire_owned() => match permit {
                Ok(permit) => permit,
                Err(_) => break,
            },
        };
        let (stream, _) = tokio::select! {
            () = &mut shutdown => break,
            accepted = listener.accept() => accepted.map_err(Error::Serve)?,
        };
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
    let _ = tokio::time::timeout(GRACE, graceful.shutdown()).await;
    Ok(())
}
