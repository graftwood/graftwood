//! The daemon in front of a real server, over its Unix socket.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::time::{Duration, Instant};

use graftwood_core::{
    Change, ChangesetInfo, CreateChangeset, DaemonInfo, EntryKind, ErrorBody, FrameWriter,
    ObjectKind, RefValue, RepoPath, UpdateRef, object_id,
};
use support::{Stub, ask, daemon, direct, real_server, unreachable};

#[test]
fn requests_through_the_daemon_get_the_servers_answers_errors_included() {
    let server = real_server();
    let socket = daemon(&server, 4, 4);

    let blob = b"hello";
    let mut frames = FrameWriter::new();
    frames.push(object_id(ObjectKind::Blob, blob), blob);
    let frames = frames.finish();

    for (method, target, body) in [
        ("GET", "/v1/version", &b""[..]),
        ("GET", "/v1/refs/nope", &b""[..]),
        ("GET", "/v1/changesets/not-an-id", &b""[..]),
        ("POST", "/v1/changesets", &b"{not json"[..]),
        ("POST", "/v1/blobs", &frames[..]),
        ("GET", "/v1/no-such-route", &b""[..]),
    ] {
        let through = ask(&socket, method, target, body);
        let straight = direct(&server, method, target, body);
        assert_eq!(through, straight, "{method} {target}");
    }
}

#[test]
fn a_ref_written_through_the_daemon_is_read_back_through_it() {
    let server = real_server();
    let socket = daemon(&server, 4, 4);
    let blob = b"payload";
    let id = object_id(ObjectKind::Blob, blob);
    let mut frames = FrameWriter::new();
    frames.push(id, blob);
    assert_eq!(
        ask(&socket, "POST", "/v1/blobs", &frames.finish()).status,
        200
    );

    let change = Change::Upsert {
        path: RepoPath::new("a.txt").unwrap(),
        kind: EntryKind::File,
        blob: id,
    };
    let create = CreateChangeset::new(vec![], vec![change], "t", "m");
    let created = ask(
        &socket,
        "POST",
        "/v1/changesets",
        &serde_json::to_vec(&create).unwrap(),
    );
    assert_eq!(
        created.status,
        200,
        "{}",
        String::from_utf8_lossy(&created.body)
    );
    let info: ChangesetInfo = serde_json::from_slice(&created.body).unwrap();

    let swap = UpdateRef::new(None, info.id);
    let moved = ask(
        &socket,
        "POST",
        "/v1/refs/main",
        &serde_json::to_vec(&swap).unwrap(),
    );
    assert_eq!(moved.status, 200);
    let read = ask(&socket, "GET", "/v1/refs/main", b"");
    let value: RefValue = serde_json::from_slice(&read.body).unwrap();
    assert_eq!(value.target, info.id);
    assert_eq!(read, direct(&server, "GET", "/v1/refs/main", b""));

    // The second swap expects a ref that is not there any more: the server's
    // conflict comes back intact.
    let lost = ask(
        &socket,
        "POST",
        "/v1/refs/main",
        &serde_json::to_vec(&swap).unwrap(),
    );
    let body: ErrorBody = serde_json::from_slice(&lost.body).unwrap();
    assert_eq!((lost.status, body.code.as_str()), (409, "RefConflict"));
}

#[test]
fn the_daemon_says_which_upstream_it_forwards_to_and_who_it_is() {
    let server = real_server();
    let first = daemon(&server, 4, 4);
    let second = daemon(&server, 4, 4);
    let info = |socket| -> DaemonInfo {
        let answer = ask(socket, "GET", "/v1/daemon", b"");
        assert_eq!(answer.status, 200);
        serde_json::from_slice(&answer.body).unwrap()
    };
    let (first, second) = (info(&first), info(&second));
    assert_eq!(first.upstream, server);
    assert_ne!(first.instance, second.instance);
}

#[test]
fn the_daemon_is_alive_when_its_upstream_is_not() {
    let socket = daemon(&unreachable(), 4, 4);
    let answer = ask(&socket, "GET", "/healthz", b"");
    assert_eq!((answer.status, answer.body), (200, b"ok".to_vec()));
}

#[test]
fn an_unreachable_upstream_is_unavailable() {
    let socket = daemon(&unreachable(), 4, 4);
    let answer = ask(&socket, "GET", "/v1/version", b"");
    assert_eq!(answer.status, 503);
    let body: ErrorBody = serde_json::from_slice(&answer.body).unwrap();
    assert_eq!(body.code, "Unavailable");
}

#[test]
fn methods_the_server_does_not_serve_are_refused_without_asking_it() {
    let stub = Stub::start();
    let socket = daemon(&stub.base, 4, 4);
    assert_eq!(ask(&socket, "DELETE", "/v1/refs/main", b"").status, 405);
    assert_eq!(stub.arrived(), 0);
}

#[test]
fn a_daemon_at_its_bound_answers_unavailable_and_recovers() {
    let stub = Stub::start();
    let socket = daemon(&stub.base, 1, 0);

    let held = {
        let socket = socket.clone();
        std::thread::spawn(move || ask(&socket, "GET", "/v1/slow", b""))
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while stub.arrived() < 1 {
        assert!(Instant::now() < deadline, "the first request never arrived");
        std::thread::sleep(Duration::from_millis(5));
    }

    let refused = ask(&socket, "GET", "/v1/other", b"");
    assert_eq!(refused.status, 503);
    let body: ErrorBody = serde_json::from_slice(&refused.body).unwrap();
    assert_eq!(body.code, "Unavailable");
    assert_eq!(
        stub.arrived(),
        1,
        "the refused request never reached the upstream"
    );

    stub.open();
    assert_eq!(held.join().unwrap().body, b"slow");
    assert_eq!(ask(&socket, "GET", "/v1/other", b"").status, 200);
}

#[test]
fn a_ref_listing_goes_to_the_server_each_time_and_is_never_kept() {
    let server = real_server();
    let socket = daemon(&server, 4, 4);
    let empty = ask(&socket, "GET", "/v1/refs?limit=10", b"");
    assert_eq!(empty, direct(&server, "GET", "/v1/refs?limit=10", b""));
    let none: graftwood_core::RefPage = serde_json::from_slice(&empty.body).unwrap();
    assert_eq!(none.refs, []);

    let blob = b"listed";
    let id = object_id(ObjectKind::Blob, blob);
    let mut frames = FrameWriter::new();
    frames.push(id, blob);
    assert_eq!(
        ask(&socket, "POST", "/v1/blobs", &frames.finish()).status,
        200
    );
    let change = Change::Upsert {
        path: RepoPath::new("a.txt").unwrap(),
        kind: EntryKind::File,
        blob: id,
    };
    let create = CreateChangeset::new(vec![], vec![change], "t", "m");
    let created = ask(
        &socket,
        "POST",
        "/v1/changesets",
        &serde_json::to_vec(&create).unwrap(),
    );
    let info: ChangesetInfo = serde_json::from_slice(&created.body).unwrap();
    let swap = UpdateRef::new(None, info.id);
    assert_eq!(
        ask(
            &socket,
            "POST",
            "/v1/refs/main",
            &serde_json::to_vec(&swap).unwrap()
        )
        .status,
        200
    );

    // The same request now answers with the ref, so the empty answer was not kept.
    let after = ask(&socket, "GET", "/v1/refs?limit=10", b"");
    assert_eq!(after, direct(&server, "GET", "/v1/refs?limit=10", b""));
    let page: graftwood_core::RefPage = serde_json::from_slice(&after.body).unwrap();
    assert_eq!(page.refs.len(), 1);
    let bad = ask(&socket, "GET", "/v1/refs?limit=0", b"");
    assert_eq!(bad, direct(&server, "GET", "/v1/refs?limit=0", b""));
    assert_eq!(bad.status, 400);
}

#[test]
fn a_chain_goes_through_the_daemon_and_the_servers_refusal_comes_back_unchanged() {
    let server = real_server();
    let socket = daemon(&server, 4, 4);
    let blob = b"chained";
    let id = object_id(ObjectKind::Blob, blob);
    let mut frames = FrameWriter::new();
    frames.push(id, blob);
    assert_eq!(
        ask(&socket, "POST", "/v1/blobs", &frames.finish()).status,
        200
    );
    let root = CreateChangeset::new(
        vec![],
        vec![Change::Upsert {
            path: RepoPath::new("a.txt").unwrap(),
            kind: EntryKind::File,
            blob: id,
        }],
        "t",
        "root",
    );
    let created = ask(
        &socket,
        "POST",
        "/v1/changesets",
        &serde_json::to_vec(&root).unwrap(),
    );
    let info: ChangesetInfo = serde_json::from_slice(&created.body).unwrap();
    let chain = graftwood_core::CreateChain::new(
        vec![info.id],
        vec![graftwood_core::ChainItem::new(
            vec![Change::Upsert {
                path: RepoPath::new("b.txt").unwrap(),
                kind: EntryKind::File,
                blob: id,
            }],
            "t",
            "next",
        )],
    );
    let body = serde_json::to_vec(&chain).unwrap();
    let through = ask(&socket, "POST", "/v1/changesets/chain", &body);
    assert_eq!(through.status, 200);
    let made: graftwood_core::ChainCreated = serde_json::from_slice(&through.body).unwrap();
    assert_eq!(made.changesets.len(), 1);
    // An error from the server comes back through the daemon exactly as it would directly.
    let empty =
        serde_json::to_vec(&graftwood_core::CreateChain::new(vec![info.id], vec![])).unwrap();
    let refused = ask(&socket, "POST", "/v1/changesets/chain", &empty);
    assert_eq!(refused.status, 400);
    assert_eq!(
        refused,
        direct(&server, "POST", "/v1/changesets/chain", &empty)
    );
}

#[test]
fn a_blame_goes_through_the_daemon_and_comes_back_the_same() {
    let server = real_server();
    let socket = daemon(&server, 4, 4);
    let mut tip: Option<ChangesetInfo> = None;
    for text in ["one\ntwo\n", "one\nTWO\nthree\n"] {
        let blob = text.as_bytes();
        let id = object_id(ObjectKind::Blob, blob);
        let mut frames = FrameWriter::new();
        frames.push(id, blob);
        assert_eq!(
            ask(&socket, "POST", "/v1/blobs", &frames.finish()).status,
            200
        );
        let change = Change::Upsert {
            path: RepoPath::new("a.txt").unwrap(),
            kind: EntryKind::File,
            blob: id,
        };
        let create = CreateChangeset::new(
            tip.iter().map(|info| info.id).collect(),
            vec![change],
            "t",
            text,
        );
        let created = ask(
            &socket,
            "POST",
            "/v1/changesets",
            &serde_json::to_vec(&create).unwrap(),
        );
        assert_eq!(created.status, 200);
        tip = Some(serde_json::from_slice(&created.body).unwrap());
    }
    let url = format!("/v1/changesets/{}/blame/a.txt", tip.unwrap().id);
    let through = ask(&socket, "GET", &url, b"");
    assert_eq!(through.status, 200);
    let answer: graftwood_core::BlameResponse = serde_json::from_slice(&through.body).unwrap();
    assert_eq!(answer.lines, 3);
    assert_eq!(
        answer.runs.len(),
        2,
        "`one` from the first changeset, then `TWO` and `three` from the second"
    );
    assert_eq!(through, direct(&server, "GET", &url, b""));
    let missing = format!("/v1/changesets/{}/blame/nope.txt", "0".repeat(64));
    assert_eq!(
        ask(&socket, "GET", &missing, b""),
        direct(&server, "GET", &missing, b"")
    );
}
