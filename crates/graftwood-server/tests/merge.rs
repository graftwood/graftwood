//! Two writers who edit different parts of one file both land: the second landing merges by line, on a
//! durable server, and the merged file survives a restart. Overlapping edits still conflict.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[expect(
    dead_code,
    reason = "this file uses a few of the helpers the durable tests share"
)]
mod common;

use common::{Scratch, commit, get_bytes, get_json, main_ref, move_ref, post_json, start_on};
use graftwood_core::{ChangesetRecord, LandRequest, LandResponse};

const SIX: &[u8] = b"a\nb\nc\nd\ne\nf\n";

#[cfg(unix)]
#[test]
fn disjoint_edits_to_one_file_land_together_and_survive_a_restart() {
    let scratch = Scratch::new("merge");
    let data = scratch.data();
    let server = start_on(&data);
    let base = server.base.clone();
    let root = commit(&base, vec![], "f.txt", SIX);
    move_ref(&base, None, root.id);
    let first = commit(&base, vec![root.id], "f.txt", b"A\nb\nc\nd\ne\nf\n");
    let second = commit(&base, vec![root.id], "f.txt", b"a\nb\nc\nd\ne\nF\n");

    let land = |id| -> (u16, serde_json::Value) {
        post_json(&format!("{base}/v1/land"), &LandRequest::new(id, "main"))
    };
    let (status, body) = land(first.id);
    assert_eq!(status, 200, "{body}");
    let (status, body) = land(second.id);
    assert_eq!(
        status, 200,
        "a stale landing merges instead of conflicting: {body}"
    );
    let landed: LandResponse = serde_json::from_value(body).unwrap();
    assert!(landed.moved);
    assert_eq!(main_ref(&base).target, landed.landed);

    let url = format!("{base}/v1/changesets/{}/files/f.txt", landed.landed);
    assert_eq!(get_bytes(&url), (200, b"A\nb\nc\nd\ne\nF\n".to_vec()));
    let (_, body) = get_json(&format!("{base}/v1/changesets/{}", landed.landed));
    let record: ChangesetRecord = serde_json::from_value(body).unwrap();
    assert_eq!(record.changeset.metadata["merged"], "f.txt");
    assert_eq!(
        record.changeset.metadata["rebased-from"],
        second.id.to_string()
    );

    // A restart keeps the merged blob and the changeset that names it.
    assert_eq!(get_bytes(&format!("{base}/healthz")), (200, b"ok".to_vec()));
    assert!(server.terminate().success());
    let restarted = start_on(&data);
    let url = format!(
        "{}/v1/changesets/{}/files/f.txt",
        restarted.base, landed.landed
    );
    assert_eq!(get_bytes(&url), (200, b"A\nb\nc\nd\ne\nF\n".to_vec()));
}

#[test]
fn overlapping_edits_still_conflict_and_say_which_path() {
    let scratch = Scratch::new("merge-conflict");
    let server = start_on(&scratch.data());
    let base = &server.base;
    let root = commit(base, vec![], "f.txt", SIX);
    move_ref(base, None, root.id);
    let one = commit(base, vec![root.id], "f.txt", b"X\nb\nc\nd\ne\nf\n");
    let other = commit(base, vec![root.id], "f.txt", b"Y\nb\nc\nd\ne\nf\n");
    let (status, _) = post_json(
        &format!("{base}/v1/land"),
        &LandRequest::new(one.id, "main"),
    );
    assert_eq!(status, 200);
    let (status, body) = post_json(
        &format!("{base}/v1/land"),
        &LandRequest::new(other.id, "main"),
    );
    assert_eq!(
        (status, body["code"].as_str()),
        (409, Some("MergeConflict"))
    );
    assert_eq!(body["paths"], serde_json::json!(["f.txt"]));
}
