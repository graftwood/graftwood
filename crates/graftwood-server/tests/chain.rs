//! `POST /v1/changesets/chain` over real HTTP: a run of changesets in one request, a failing item
//! named by position with the earlier ones kept, and the limits.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[expect(
    dead_code,
    reason = "this file uses a few of the helpers the durable tests share"
)]
mod common;

use common::{commit, get_json, post_json, try_start, upload};
use graftwood_core::{
    ChainCreated, ChainItem, Change, CreateChain, EntryKind, MAX_CHAIN, ObjectId, RepoPath,
};

fn item(base: &str, name: &str) -> ChainItem {
    let blob = upload(base, name.as_bytes());
    ChainItem::new(
        vec![Change::Upsert {
            path: RepoPath::new(name).unwrap(),
            kind: EntryKind::File,
            blob,
        }],
        "chain",
        format!("add {name}"),
    )
}

fn started() -> (common::Running, ObjectId) {
    let server = try_start(&["--listen", "127.0.0.1:0"]).unwrap();
    let root = commit(&server.base, vec![], "root.txt", b"root").id;
    (server, root)
}

#[test]
fn a_chain_creates_each_changeset_on_the_one_before() {
    let (server, root) = started();
    let base = &server.base;
    let items = ["a.txt", "b.txt", "c.txt"]
        .map(|name| item(base, name))
        .to_vec();
    let (status, body) = post_json(
        &format!("{base}/v1/changesets/chain"),
        &CreateChain::new(vec![root], items),
    );
    assert_eq!(status, 200, "{body}");
    let created: ChainCreated = serde_json::from_value(body).unwrap();
    assert_eq!(created.changesets.len(), 3);
    let lsns: Vec<u64> = created.changesets.iter().map(|info| info.lsn).collect();
    assert_eq!(lsns, [2, 3, 4], "log positions rise by one");
    let (_, record) = get_json(&format!(
        "{base}/v1/changesets/{}",
        created.changesets[1].id
    ));
    assert_eq!(
        record["parents"],
        serde_json::json!([created.changesets[0].id.to_string()])
    );
    let (_, first) = get_json(&format!(
        "{base}/v1/changesets/{}",
        created.changesets[0].id
    ));
    assert_eq!(first["parents"], serde_json::json!([root.to_string()]));
}

#[test]
fn a_failing_item_is_named_its_error_code_is_its_own_and_the_earlier_ones_stay() {
    let (server, root) = started();
    let base = &server.base;
    let good = item(base, "a.txt");
    let bad = ChainItem::new(
        vec![Change::Delete {
            path: RepoPath::new("never-there.txt").unwrap(),
        }],
        "chain",
        "bad",
    );
    let (status, body) = post_json(
        &format!("{base}/v1/changesets/chain"),
        &CreateChain::new(vec![root], vec![good, bad, item(base, "z.txt")]),
    );
    assert_eq!(status, 400);
    assert_eq!(body["code"], "InvalidChange");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .starts_with("changeset 1 of the chain: "),
        "{body}"
    );
    // The item before the failure was created (log position 2) and nothing after it was: the
    // next changeset takes position 3.
    assert_eq!(commit(base, vec![root], "next.txt", b"next").lsn, 3);
}

#[test]
fn an_empty_chain_and_one_past_the_limit_are_refused() {
    let (server, root) = started();
    let base = &server.base;
    let (status, body) = post_json(
        &format!("{base}/v1/changesets/chain"),
        &CreateChain::new(vec![root], vec![]),
    );
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("LimitExceeded"))
    );
    let one = item(base, "a.txt");
    let (status, body) = post_json(
        &format!("{base}/v1/changesets/chain"),
        &CreateChain::new(vec![root], vec![one; MAX_CHAIN + 1]),
    );
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("LimitExceeded"))
    );
}
