//! `GET /v1/refs`: refs in pages over real HTTP, the server's maximum page, a bad cursor,
//! and that the listing and `/v1/refs/{name}` do not collide.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[expect(
    dead_code,
    reason = "this file uses a few of the helpers the durable tests share"
)]
mod common;

use common::{commit, get_json, post_json, try_start};
use graftwood_core::{ObjectId, RefPage, UpdateRef};

/// A server with a ref for each of `names`, all on one changeset: its base URL and the guard.
fn with_refs(extra: &[&str], names: &[&str]) -> (common::Running, ObjectId) {
    let mut args = vec!["--listen", "127.0.0.1:0"];
    args.extend_from_slice(extra);
    let server = try_start(&args).unwrap();
    let info = commit(&server.base, vec![], "a.txt", b"a");
    for name in names {
        let (status, body) = post_json(
            &format!("{}/v1/refs/{name}", server.base),
            &UpdateRef::new(None, info.id),
        );
        assert_eq!(status, 200, "{name}: {body}");
    }
    (server, info.id)
}

fn page(base: &str, query: &str) -> (u16, serde_json::Value) {
    get_json(&format!("{base}/v1/refs{query}"))
}

fn names(body: &serde_json::Value) -> Vec<String> {
    body["refs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn following_next_lists_every_ref_once_in_name_order() {
    let (server, _) = with_refs(&[], &["main", "e", "b", "d", "a", "c"]);
    let mut seen = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let query = after.as_deref().map_or("?limit=2".to_owned(), |after| {
            format!("?limit=2&after={after}")
        });
        let (status, body) = page(&server.base, &query);
        assert_eq!(status, 200, "{body}");
        seen.extend(names(&body));
        let parsed: RefPage = serde_json::from_value(body).unwrap();
        match parsed.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    assert_eq!(seen, ["a", "b", "c", "d", "e", "main"]);
}

#[test]
fn a_request_with_no_fields_is_the_first_page_and_a_prefix_matches_whole_segments() {
    let (server, _) = with_refs(&[], &["main", "release/1", "release/2", "releases"]);
    let (status, body) = page(&server.base, "");
    assert_eq!(status, 200);
    assert_eq!(names(&body), ["main", "release/1", "release/2", "releases"]);
    assert!(body.get("next").is_none(), "no next on the last page");
    let (_, body) = page(&server.base, "?prefix=release");
    assert_eq!(names(&body), ["release/1", "release/2"]);
}

#[test]
fn the_servers_maximum_lowers_a_larger_limit_and_means_the_page_when_none_is_given() {
    let (server, _) = with_refs(&["--max-ref-page", "2"], &["a", "b", "c", "d"]);
    let (_, body) = page(&server.base, "?limit=1000");
    assert_eq!(names(&body), ["a", "b"]);
    assert_eq!(body["next"], "b");
    let (_, body) = page(&server.base, "");
    assert_eq!(
        names(&body),
        ["a", "b"],
        "a missing limit means the maximum"
    );
}

#[test]
fn a_cursor_outside_the_prefix_and_a_zero_limit_are_invalid_arguments() {
    let (server, _) = with_refs(&[], &["main", "release/1"]);
    for query in ["?prefix=release&after=main", "?limit=0"] {
        let (status, body) = page(&server.base, query);
        assert_eq!(
            (status, body["code"].as_str()),
            (400, Some("InvalidArgument")),
            "{query}"
        );
    }
}

#[test]
fn the_listing_and_a_ref_named_in_the_path_are_different_routes() {
    let (server, id) = with_refs(&[], &["main"]);
    let (status, body) = get_json(&format!("{}/v1/refs/main", server.base));
    assert_eq!(status, 200);
    assert_eq!(body["target"], id.to_string());
    let (status, body) = page(&server.base, "");
    assert_eq!((status, names(&body)), (200, vec!["main".to_owned()]));
}
