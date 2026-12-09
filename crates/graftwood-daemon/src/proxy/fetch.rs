//! The two routes that touch the node store: fetching objects and uploading
//! blobs.
//!
//! **`POST /v1/objects`** answers what the store holds and fetches the rest
//! from the upstream in one request, checking every object against its id
//! before it is stored or returned. Objects another request is already
//! fetching are waited for, not fetched twice (`objects/mod.rs`). A request the
//! store can answer whole never reaches the upstream.
//!
//! **`POST /v1/blobs`** goes to the upstream first, unchanged, and the blobs
//! are stored here only after the upstream has acknowledged them. The store
//! never holds an object that was not received from the upstream or delivered
//! to it.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Request, State};
use axum::response::Response;
use graftwood_core::FetchObjects;
use graftwood_tier::answer;

use super::{Proxy, pass_on};

/// `POST /v1/objects`.
pub(super) async fn objects(
    State(proxy): State<Arc<Proxy>>,
    Json(request): Json<FetchObjects>,
) -> Response {
    graftwood_tier::serve_objects(
        &proxy.objects,
        &proxy.bound,
        &proxy.object_source,
        request.ids,
    )
    .await
}

/// `POST /v1/blobs`.
pub(super) async fn blobs(State(proxy): State<Arc<Proxy>>, request: Request) -> Response {
    match pass_on(&proxy, request).await {
        Ok((forwarded, body)) => {
            if forwarded.status == 200 {
                let node = Arc::clone(&proxy.objects);
                // A failed join only means the copy was not kept.
                let _ = tokio::task::spawn_blocking(move || node.remember_blobs(&body)).await;
            }
            answer(forwarded)
        }
        Err(response) => *response,
    }
}
