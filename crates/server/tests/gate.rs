//! Merging takes no lock, and moving a release ref can be made to wait for a
//! gate (task 7.7, ADR 0051).

mod common;

use std::sync::{Arc, Barrier};
use std::time::Duration;

use common::*;
use graftwood_core::{Change, ChangesetId, FileMode, RefName, RepoId, RepoPath};
use graftwood_proto::wire::{ErrorCode, Request, Response};
use graftwood_proto::{LandOutcome, MoveMode, NewChangeset};
use graftwood_server::gate::{Gates, HttpGate};
use graftwood_server::webhook::verify;
use graftwood_server::{InMemoryServer, ServerError};

fn repo() -> RepoId {
    RepoId::new("mono").unwrap()
}

fn name(n: &str) -> RefName {
    RefName::new(n).unwrap()
}

fn commit(
    server: &InMemoryServer,
    parent: Option<ChangesetId>,
    file: &str,
    text: &str,
) -> ChangesetId {
    let blob = server
        .upload_blob(&repo(), text.as_bytes().to_vec())
        .unwrap();
    server
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: parent.into_iter().collect(),
                changes: vec![Change::Upsert {
                    path: RepoPath::new(file).unwrap(),
                    blob,
                    mode: FileMode::Regular,
                }],
                author: "dev".into(),
                message: text.into(),
                timestamp_secs: 1,
            },
        )
        .unwrap()
        .id
}

fn gated(receiver: &Receiver, fail_open: bool) -> InMemoryServer {
    let gates = Gates::http(
        vec![HttpGate {
            refs: vec!["release/*".into()],
            url: receiver.url(),
            secret: Some(b"gate-secret".to_vec()),
            fail_open,
        }],
        Duration::from_secs(2),
    );
    InMemoryServer::in_memory().with_ref_gate(Arc::new(gates))
}

fn refused(r: &Result<graftwood_proto::RefMove, ServerError>) -> Option<(bool, String)> {
    match r {
        Err(ServerError::RefGate { refused, reason }) => Some((*refused, reason.clone())),
        _ => None,
    }
}

#[test]
fn a_release_ref_moves_only_when_the_gate_says_yes_and_main_never_asks() {
    let rx = Receiver::start();
    let server = gated(&rx, false);
    let c1 = commit(&server, None, "a.txt", "one");

    // main is not gated: no question is asked.
    server
        .move_ref(&repo(), &name("main"), None, c1, MoveMode::FastForwardOnly)
        .unwrap();
    assert!(rx.seen().is_empty());

    // The gate says no, with a reason, and the ref does not move.
    *rx.script.lock().unwrap() = vec![403];
    *rx.reply_body.lock().unwrap() = "the nightly run has not passed".into();
    let denied = server.move_ref(
        &repo(),
        &name("release/1"),
        None,
        c1,
        MoveMode::FastForwardOnly,
    );
    assert_eq!(
        refused(&denied),
        Some((true, "the nightly run has not passed".to_owned()))
    );
    assert_eq!(server.get_ref(&repo(), &name("release/1")).unwrap(), None);

    // The question says what is being moved, and is signed.
    let asked = rx.seen();
    assert_eq!(asked.len(), 1);
    let body: serde_json::Value = serde_json::from_slice(&asked[0].body).unwrap();
    assert_eq!(body["event"], "ref.gate");
    assert_eq!(body["version"], 1);
    assert_eq!(
        (body["repo"].as_str(), body["ref"].as_str()),
        (Some("mono"), Some("release/1"))
    );
    assert_eq!(body["old"], serde_json::Value::Null);
    assert_eq!(body["new"], c1.to_hex());
    assert!(verify(
        b"gate-secret",
        &asked[0].body,
        &asked[0].headers["x-graftwood-signature"]
    ));

    // Now it says yes.
    *rx.reply_body.lock().unwrap() = String::new();
    server
        .move_ref(
            &repo(),
            &name("release/1"),
            None,
            c1,
            MoveMode::FastForwardOnly,
        )
        .unwrap();
    assert_eq!(
        server.get_ref(&repo(), &name("release/1")).unwrap(),
        Some(c1)
    );

    // A retry of a move that already happened is not asked about again.
    *rx.script.lock().unwrap() = vec![403];
    let before = rx.seen().len();
    let again = server
        .move_ref(
            &repo(),
            &name("release/1"),
            None,
            c1,
            MoveMode::FastForwardOnly,
        )
        .unwrap();
    assert_eq!(again, graftwood_proto::RefMove::Unchanged);
    assert_eq!(rx.seen().len(), before);
}

#[test]
fn deleting_a_release_ref_is_gated_too() {
    let rx = Receiver::start();
    let server = gated(&rx, false);
    let c1 = commit(&server, None, "a.txt", "one");
    server
        .move_ref(
            &repo(),
            &name("release/1"),
            None,
            c1,
            MoveMode::FastForwardOnly,
        )
        .unwrap();
    *rx.script.lock().unwrap() = vec![409];
    let denied = server.delete_ref(&repo(), &name("release/1"), c1);
    assert!(matches!(
        denied,
        Err(ServerError::RefGate { refused: true, .. })
    ));
    assert_eq!(
        server.get_ref(&repo(), &name("release/1")).unwrap(),
        Some(c1)
    );
    let seen = rx.seen();
    let last: serde_json::Value = serde_json::from_slice(&seen.last().unwrap().body).unwrap();
    assert_eq!(
        last["new"],
        serde_json::Value::Null,
        "a deletion has no new value"
    );
    server.delete_ref(&repo(), &name("release/1"), c1).unwrap();
    assert_eq!(server.get_ref(&repo(), &name("release/1")).unwrap(), None);
}

#[test]
fn a_gate_that_cannot_be_asked_holds_the_move_unless_it_was_set_to_fail_open() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let down = Receiver::start();
    let url_down = format!("http://{port}/gate");
    let make = |fail_open: bool| {
        InMemoryServer::in_memory().with_ref_gate(Arc::new(Gates::http(
            vec![HttpGate {
                refs: vec![],
                url: url_down.clone(),
                secret: None,
                fail_open,
            }],
            Duration::from_secs(2),
        )))
    };
    drop(down);
    for (fail_open, moves) in [(false, false), (true, true)] {
        let server = make(fail_open);
        let c1 = commit(&server, None, "a.txt", "one");
        let result = server.move_ref(
            &repo(),
            &name("release/1"),
            None,
            c1,
            MoveMode::FastForwardOnly,
        );
        assert_eq!(result.is_ok(), moves, "fail_open={fail_open}: {result:?}");
        if !moves {
            assert_eq!(
                refused(&result).map(|r| r.0),
                Some(false),
                "unavailable, not refused"
            );
        }
    }
    // An answer that is neither yes nor no is also "could not be asked".
    let rx = Receiver::start();
    *rx.script.lock().unwrap() = vec![500];
    let server = gated(&rx, false);
    let c1 = commit(&server, None, "a.txt", "one");
    let result = server.move_ref(
        &repo(),
        &name("release/1"),
        None,
        c1,
        MoveMode::FastForwardOnly,
    );
    assert_eq!(refused(&result).map(|r| r.0), Some(false));
}

#[test]
fn over_the_wire_a_refusal_is_forbidden_and_an_unreachable_gate_is_unavailable() {
    let rx = Receiver::start();
    let server = gated(&rx, false);
    let c1 = commit(&server, None, "a.txt", "one");
    let mv = |server: &InMemoryServer| {
        server.dispatch(Request::MoveRef {
            repo: repo(),
            name: name("release/1"),
            expected: None,
            new: c1,
            mode: MoveMode::FastForwardOnly,
        })
    };
    *rx.script.lock().unwrap() = vec![403];
    assert_eq!(mv(&server).unwrap_err().code, ErrorCode::Forbidden);
    *rx.script.lock().unwrap() = vec![503];
    assert_eq!(mv(&server).unwrap_err().code, ErrorCode::Unavailable);
    assert!(matches!(mv(&server), Ok(Response::RefMove(_))));
}

#[test]
fn landing_on_a_gated_ref_waits_for_the_gate_and_leaves_the_ref_alone_meanwhile() {
    let rx = Receiver::start();
    let server = gated(&rx, false);
    let c1 = commit(&server, None, "a.txt", "one");
    let c2 = commit(&server, Some(c1), "b.txt", "two");
    server.land(&repo(), &c1, &name("release/1")).ok();
    assert_eq!(
        server.get_ref(&repo(), &name("release/1")).unwrap(),
        Some(c1)
    );

    *rx.script.lock().unwrap() = vec![403];
    let denied = server.land(&repo(), &c2, &name("release/1"));
    assert!(
        matches!(denied, Err(ServerError::RefGate { refused: true, .. })),
        "{denied:?}"
    );
    assert_eq!(
        server.get_ref(&repo(), &name("release/1")).unwrap(),
        Some(c1)
    );
    assert!(matches!(
        server.land(&repo(), &c2, &name("release/1")).unwrap(),
        LandOutcome::Landed { .. }
    ));
    assert_eq!(
        server.get_ref(&repo(), &name("release/1")).unwrap(),
        Some(c2)
    );
}

#[test]
fn many_landers_at_once_all_land_with_no_lock_and_main_stays_a_straight_line() {
    // A gate on release refs does not slow main: no question is ever asked.
    let rx = Receiver::start();
    let server = Arc::new(gated(&rx, false));
    let base = commit(&server, None, "base.txt", "base");
    server
        .move_ref(
            &repo(),
            &name("main"),
            None,
            base,
            MoveMode::FastForwardOnly,
        )
        .unwrap();
    const N: usize = 16;
    // Every one starts from the same base, as agents working in parallel do.
    let work: Vec<ChangesetId> = (0..N)
        .map(|i| {
            commit(
                &server,
                Some(base),
                &format!("work{i}.txt"),
                &format!("work {i}"),
            )
        })
        .collect();
    let barrier = Arc::new(Barrier::new(N));
    let threads: Vec<_> = work
        .iter()
        .map(|id| {
            let (server, barrier, id) = (Arc::clone(&server), Arc::clone(&barrier), *id);
            std::thread::spawn(move || {
                barrier.wait();
                server.land(&repo(), &id, &name("main")).unwrap()
            })
        })
        .collect();
    let outcomes: Vec<LandOutcome> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert!(
        outcomes
            .iter()
            .all(|o| matches!(o, LandOutcome::Landed { .. })),
        "{outcomes:?}"
    );

    // Every change is in main, and main is one line with no merge commits.
    let head = server.get_ref(&repo(), &name("main")).unwrap().unwrap();
    let files = server.files_at(&repo(), &head).unwrap();
    assert_eq!(files.len(), N + 1);
    let mut length = 0;
    let mut at = head;
    loop {
        let cs = graftwood_proto::ObjectService::get_changeset(&*server, &repo(), &at)
            .unwrap()
            .unwrap();
        assert!(cs.parents().len() <= 1, "no merges");
        length += 1;
        match cs.first_parent() {
            Some(p) => at = *p,
            None => break,
        }
    }
    assert_eq!(length, N + 1);
    assert!(rx.seen().is_empty(), "the gate was never asked about main");
}
