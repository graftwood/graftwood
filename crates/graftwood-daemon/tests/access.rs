//! A daemon in front of a server that requires tokens holds no credential of its own: it passes on the
//! `Authorization` header of the client it serves, and a client without one is refused by the server.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::time::Duration;

use graftwood_core::{FetchObjects, FrameWriter, ObjectKind, object_id};
use support::{ask_as, closed_server, daemon, make_token};

/// Waits until the server accepts a token it has just been given (it rereads its file each second).
fn wait_accepted(base: &str, token: &str) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    for _ in 0..60 {
        let status = agent
            .get(&format!("{base}/v1/refs"))
            .header("authorization", format!("Bearer {token}"))
            .call()
            .unwrap()
            .status()
            .as_u16();
        if status == 200 {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the server never accepted the token");
}

#[test]
fn the_daemon_passes_on_the_clients_credential_and_holds_none_of_its_own() {
    let (server, file) = closed_server("access");
    let reader = make_token(&file, "reader", &["read"]);
    let writer = make_token(&file, "writer", &["write"]);
    wait_accepted(&server, &reader);
    let socket = daemon(&server, 4, 4);

    // Relayed requests: no token is the server's `401`, a token without the scope its `403`.
    let without = ask_as(&socket, "GET", "/v1/refs", b"", None);
    assert_eq!(without.status, 401);
    assert!(String::from_utf8_lossy(&without.body).contains("Unauthenticated"));
    assert_eq!(
        ask_as(&socket, "GET", "/v1/refs", b"", Some(&reader)).status,
        200
    );
    assert_eq!(
        ask_as(&socket, "GET", "/v1/refs", b"", Some(&writer)).status,
        403
    );
    assert_eq!(
        ask_as(&socket, "GET", "/v1/refs", b"", Some("gw1_nope")).status,
        401
    );

    // An upload goes through with the writer's token, and the daemon keeps a copy only after
    // the server accepts it.
    let blob = b"through the daemon";
    let id = object_id(ObjectKind::Blob, blob);
    let mut frames = FrameWriter::new();
    frames.push(id, blob);
    let frames = frames.finish();
    assert_eq!(
        ask_as(&socket, "POST", "/v1/blobs", &frames, None).status,
        401
    );
    assert_eq!(
        ask_as(&socket, "POST", "/v1/blobs", &frames, Some(&reader)).status,
        403
    );
    assert_eq!(
        ask_as(&socket, "POST", "/v1/blobs", &frames, Some(&writer)).status,
        200
    );

    // An object it must fetch is fetched with the reader's token, and refused without one.
    let other = b"only on the server";
    let other_id = object_id(ObjectKind::Blob, other);
    let mut direct = FrameWriter::new();
    direct.push(other_id, other);
    let admin_uploaded = ureq::post(&format!("{server}/v1/blobs"))
        .header("authorization", format!("Bearer {writer}"))
        .send(&direct.finish()[..])
        .unwrap();
    assert_eq!(admin_uploaded.status().as_u16(), 200);
    let fetch = serde_json::to_vec(&FetchObjects::new(vec![other_id])).unwrap();
    assert_eq!(
        ask_as(&socket, "POST", "/v1/objects", &fetch, None).status,
        401
    );
    assert_eq!(
        ask_as(&socket, "POST", "/v1/objects", &fetch, Some(&writer)).status,
        403
    );
    let fetched = ask_as(&socket, "POST", "/v1/objects", &fetch, Some(&reader));
    assert_eq!(fetched.status, 200);
    assert!(
        fetched
            .body
            .windows(other.len())
            .any(|window| window == other)
    );
}
