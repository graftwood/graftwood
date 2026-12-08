//! The body of `POST /v1/objects`, shared by the daemon and the cache: answer what the
//! store holds, fetch the rest from the upstream in one request within the bound, check
//! every object against its id before it is stored or returned, wait for objects another
//! request is already fetching, and answer in request order.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use graftwood::{Forwarded, ServerClient};
use graftwood_core::{ErrorBody, FetchObjects, FrameWriter, ObjectId};

use crate::{Bound, Failure, Objects, Outcome, wait_for};

/// Answers a request for `ids` from `objects`, fetching what it lacks from `upstream`
/// within `bound`.
pub async fn serve_objects(
    objects: &Arc<Objects>,
    bound: &Bound,
    upstream: &ServerClient,
    ids: Vec<ObjectId>,
) -> Response {
    let node = Arc::clone(objects);
    let wanted = ids.clone();
    let Ok(mut plan) = tokio::task::spawn_blocking(move || node.lookup(&wanted)).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut got: HashMap<ObjectId, Outcome> = plan
        .found
        .iter()
        .map(|(id, bytes)| (*id, Ok(Arc::clone(bytes))))
        .collect();

    if let Some(lead) = plan.lead.take() {
        let fetched = fetch_upstream(bound, upstream, &lead.ids()).await;
        let Ok(led) = tokio::task::spawn_blocking(move || lead.fill(fetched)).await else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        got.extend(led);
    }
    // Only now, with this request's own fetch done, wait for other requests'.
    let follow = std::mem::take(&mut plan.follow);
    let Ok(followed) = tokio::task::spawn_blocking(move || wait_for(&follow)).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    got.extend(followed);

    let mut frames = FrameWriter::new();
    for id in &ids {
        match got.get(id) {
            Some(Ok(bytes)) => frames.push(*id, bytes),
            Some(Err(failure)) => return failed(failure),
            None => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    }
    (
        [(header::CONTENT_TYPE, "application/octet-stream")],
        frames.finish(),
    )
        .into_response()
}

/// One request to the upstream for `ids`, within the bound.
async fn fetch_upstream(
    bound: &Bound,
    upstream: &ServerClient,
    ids: &[ObjectId],
) -> Result<Forwarded, Failure> {
    let Some(permit) = bound.admit().await else {
        return Err(Failure::Busy);
    };
    let body = serde_json::to_vec(&FetchObjects::new(ids.to_vec())).unwrap_or_default();
    let upstream = upstream.clone();
    let call = tokio::task::spawn_blocking(move || {
        upstream.forward_post("/v1/objects", Some("application/json"), &body)
    })
    .await;
    drop(permit);
    match call {
        Ok(Ok(forwarded)) => Ok(forwarded),
        Ok(Err(error)) => Err(Failure::Unreachable(error.to_string())),
        Err(error) => Err(Failure::Unreachable(error.to_string())),
    }
}

/// The response for an object that could not be had.
#[must_use]
pub fn failed(failure: &Failure) -> Response {
    match failure {
        Failure::Upstream(forwarded) => answer(forwarded.clone()),
        Failure::Unreachable(message) => {
            unavailable(&format!("the server cannot be reached: {message}"), None)
        }
        Failure::Busy | Failure::Abandoned => unavailable(
            "this tier is at its limit of requests to the server",
            Some(false),
        ),
        Failure::Forged(id) => (
            StatusCode::BAD_GATEWAY,
            Json(ErrorBody::new(
                "CorruptObject",
                format!("the server sent bytes that do not hash to {id}"),
            )),
        )
            .into_response(),
        Failure::Missing(id) => (
            StatusCode::BAD_GATEWAY,
            Json(ErrorBody::new(
                "NotFound",
                format!("the server's answer did not include {id}"),
            )),
        )
            .into_response(),
    }
}

/// The upstream's answer, passed back as it came.
#[must_use]
pub fn answer(forwarded: Forwarded) -> Response {
    let status = StatusCode::from_u16(forwarded.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut response = Response::new(Body::from(forwarded.body));
    *response.status_mut() = status;
    if let Some(content_type) = forwarded
        .content_type
        .and_then(|value| HeaderValue::from_str(&value).ok())
    {
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, content_type);
    }
    response
}

/// `503` with an `Unavailable` error body: retry this tier with backoff. `processed` is
/// `Some(false)` when nothing was forwarded, so a write may be repeated.
#[must_use]
pub fn unavailable(message: &str, processed: Option<bool>) -> Response {
    let mut body = ErrorBody::new("Unavailable", message);
    if let Some(processed) = processed {
        body = body.with_processed(processed);
    }
    let mut response = (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response();
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    response
}
