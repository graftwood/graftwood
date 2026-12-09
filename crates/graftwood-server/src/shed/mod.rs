//! Load shedding: the server bounds the work it accepts and answers
//! `Unavailable` past it, instead of queueing without bound.
//!
//! A request holds a slot while it is served. When all slots are taken it waits
//! in a bounded queue, and a request that cannot be queued is answered `503`
//! with an `Unavailable` body saying `processed: false` before its body is read,
//! so a shed request has done nothing and a client may repeat it. `/healthz` and
//! `/v1/version` are routed outside this layer and never shed, so a health check
//! does not make a busy server look dead.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Json;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use graftwood_core::ErrorBody;
use tokio::sync::Semaphore;

/// The bound on requests being served and waiting.
#[derive(Debug)]
pub(crate) struct Gate {
    slots: Arc<Semaphore>,
    waiting: AtomicUsize,
    max_queued: usize,
}

impl Gate {
    /// A gate that serves `max_in_flight` requests at once and queues up to
    /// `max_queued` more.
    pub(crate) fn new(max_in_flight: usize, max_queued: usize) -> Arc<Self> {
        Arc::new(Self {
            slots: Arc::new(Semaphore::new(max_in_flight)),
            waiting: AtomicUsize::new(0),
            max_queued,
        })
    }
}

/// Middleware: serve the request in a slot, queue it, or shed it.
pub(crate) async fn shed(State(gate): State<Arc<Gate>>, request: Request, next: Next) -> Response {
    let Some(permit) = slot(&gate).await else {
        return unavailable();
    };
    let response = next.run(request).await;
    drop(permit);
    response
}

/// A free slot, waiting in the queue for one if there is room to wait.
async fn slot(gate: &Gate) -> Option<tokio::sync::OwnedSemaphorePermit> {
    if let Ok(permit) = Arc::clone(&gate.slots).try_acquire_owned() {
        return Some(permit);
    }
    if gate.waiting.fetch_add(1, Ordering::SeqCst) >= gate.max_queued {
        gate.waiting.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    let acquired = Arc::clone(&gate.slots).acquire_owned().await;
    gate.waiting.fetch_sub(1, Ordering::SeqCst);
    acquired.ok()
}

/// `503` with an `Unavailable` body that says nothing was processed.
fn unavailable() -> Response {
    let body = ErrorBody::new(
        "Unavailable",
        "the server is at its limit of requests; retry",
    )
    .with_processed(false);
    let mut response = (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod test;
