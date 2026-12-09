//! The server binary under load shedding: a server told to serve no request at
//! all answers `Unavailable` before reading the body and changes nothing, and
//! still answers a health check.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[expect(
    dead_code,
    reason = "this file uses a few of the helpers the durable tests share"
)]
mod common;

use common::{get_bytes, get_json, post_json, try_start};
use graftwood_core::{ObjectId, UpdateRef};

#[test]
fn a_shed_update_changed_nothing_and_health_still_answers() {
    let server = try_start(&[
        "--listen",
        "127.0.0.1:0",
        "--max-in-flight",
        "1",
        "--max-queued",
        "0",
        "--max-connections",
        "16",
    ])
    .unwrap();
    // A server with no slots at all sheds every request.
    let server_zero = try_start(&[
        "--listen",
        "127.0.0.1:0",
        "--max-in-flight",
        "0",
        "--max-queued",
        "0",
    ])
    .unwrap();
    let base = &server_zero.base;
    let update = UpdateRef::new(None, ObjectId::from_bytes([7; 32]));
    let (status, body) = post_json(&format!("{base}/v1/refs/main"), &update);
    assert_eq!(status, 503);
    assert_eq!(body["code"], "Unavailable");
    assert_eq!(body["processed"], false);
    assert_eq!(get_bytes(&format!("{base}/healthz")), (200, b"ok".to_vec()));
    assert_eq!(get_json(&format!("{base}/v1/version")).0, 200, "never shed");
    // The ref was never created.
    assert_eq!(get_json(&format!("{base}/v1/refs/main")).0, 503);
    let ok = &server.base;
    assert_eq!(
        get_json(&format!("{ok}/v1/refs/main")).0,
        404,
        "a normal server has no such ref"
    );
}
