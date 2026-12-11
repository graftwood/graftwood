//! `GET /v1/changesets/{id}/blame/{path}` over real HTTP: runs of lines by the changeset that last
//! wrote them, and the errors the spec names.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[expect(
    dead_code,
    reason = "this file uses a few of the helpers the durable tests share"
)]
mod common;

use common::{commit, get_json, try_start};
use graftwood_core::{BlameResponse, ObjectId};

fn started() -> (common::Running, ObjectId, ObjectId) {
    let server = try_start(&["--listen", "127.0.0.1:0"]).unwrap();
    let first = commit(&server.base, vec![], "a.txt", b"one\ntwo\nthree\n").id;
    let second = commit(
        &server.base,
        vec![first],
        "a.txt",
        b"one\nTWO\nthree\nfour\n",
    )
    .id;
    (server, first, second)
}

#[test]
fn each_line_is_owned_by_the_changeset_that_wrote_it_and_runs_are_in_order() {
    let (server, first, second) = started();
    let (status, body) = get_json(&format!(
        "{}/v1/changesets/{second}/blame/a.txt",
        server.base
    ));
    assert_eq!(status, 200, "{body}");
    let answer: BlameResponse = serde_json::from_value(body).unwrap();
    assert_eq!(answer.lines, 4);
    let runs: Vec<(u32, u32, ObjectId)> = answer
        .runs
        .iter()
        .map(|run| (run.start, run.lines, run.changeset))
        .collect();
    assert_eq!(
        runs,
        [(1, 1, first), (2, 1, second), (3, 1, first), (4, 1, second)]
    );
    // The first changeset's own view: every line is its.
    let (_, body) = get_json(&format!(
        "{}/v1/changesets/{first}/blame/a.txt",
        server.base
    ));
    let own: BlameResponse = serde_json::from_value(body).unwrap();
    assert_eq!((own.lines, own.runs.len(), own.runs[0].lines), (3, 1, 3));
}

#[test]
fn a_path_with_reserved_characters_and_the_errors_the_spec_names() {
    let (server, _, second) = started();
    let base = &server.base;
    let spaced = commit(base, vec![second], "dir/my file.txt", b"x\n").id;
    let (status, body) = get_json(&format!(
        "{base}/v1/changesets/{spaced}/blame/dir/my%20file.txt"
    ));
    assert_eq!(status, 200, "{body}");
    // Missing path and a directory: NotFound. A bad id: InvalidArgument.
    for target in ["nope.txt", "dir"] {
        let (status, body) = get_json(&format!("{base}/v1/changesets/{spaced}/blame/{target}"));
        assert_eq!(
            (status, body["code"].as_str()),
            (404, Some("NotFound")),
            "{target}"
        );
    }
    let (status, body) = get_json(&format!("{base}/v1/changesets/not-an-id/blame/a.txt"));
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("InvalidArgument"))
    );
    let (status, body) = get_json(&format!(
        "{base}/v1/changesets/{}/blame/a.txt",
        "0".repeat(64)
    ));
    assert_eq!((status, body["code"].as_str()), (404, Some("NotFound")));
    // A file with a NUL byte is not text.
    let binary = commit(base, vec![spaced], "bin.dat", b"text\0more").id;
    let (status, body) = get_json(&format!("{base}/v1/changesets/{binary}/blame/bin.dat"));
    assert_eq!((status, body["code"].as_str()), (400, Some("Malformed")));
}
