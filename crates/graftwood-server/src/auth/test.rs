//! Tests for scopes, ref patterns, path limits, and the route table.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::http::Method;

use super::rules::{Need, need};
use super::types::{Entry, Kind, Principal, RefPattern, Scope};

fn entry(scopes: &[&str], paths: &[&str]) -> Entry {
    Entry {
        id: "0123456789ab".to_owned(),
        hash: "0".repeat(64),
        principal: Principal {
            id: "bot".to_owned(),
            kind: Kind::Agent,
        },
        scopes: scopes
            .iter()
            .map(|text| Scope::parse(text).unwrap())
            .collect(),
        paths: paths.iter().map(|text| (*text).to_owned()).collect(),
        expires: u64::MAX,
        created: 0,
    }
}

#[test]
fn a_pattern_is_a_name_a_prefix_or_everything() {
    let exact = RefPattern::parse("main").unwrap();
    assert!(exact.matches("main") && !exact.matches("mainline") && !exact.matches("main/x"));
    let under = RefPattern::parse("release/*").unwrap();
    assert!(under.matches("release/1") && under.matches("release/1/2"));
    assert!(!under.matches("release") && !under.matches("releases/1") && !under.matches("main"));
    let all = RefPattern::parse("*").unwrap();
    assert!(all.matches("anything") && all.matches("a/b/c"));
    for bad in ["", "/*", "a*b", "a/*/b", "*/x", "has space", "a/**"] {
        assert!(RefPattern::parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn scopes_parse_and_render_the_same_text() {
    for text in ["read", "write", "land:main", "land:release/*", "land:*"] {
        assert_eq!(Scope::parse(text).unwrap().render(), text);
    }
    for bad in ["", "admin", "land", "land:", "READ", "read ", "land:a*b"] {
        assert!(Scope::parse(bad).is_err(), "{bad:?}");
    }
    let json = serde_json::to_string(&Scope::parse("land:main").unwrap()).unwrap();
    assert_eq!(json, "\"land:main\"");
    assert!(serde_json::from_str::<Scope>("\"nonsense\"").is_err());
}

#[test]
fn a_token_holds_exactly_the_scopes_it_was_given() {
    let reader = entry(&["read"], &[]);
    assert!(reader.may_read() && !reader.may_write() && !reader.may_land_somewhere());
    let writer = entry(&["write", "land:release/*"], &[]);
    assert!(!writer.may_read() && writer.may_write());
    assert!(writer.may_land("release/1") && !writer.may_land("main"));
    assert!(writer.may_land_somewhere());
}

#[test]
fn a_path_limit_compares_whole_components() {
    let limited = entry(&["write"], &["services/api", "docs/guide.md"]);
    for ok in [
        "services/api",
        "services/api/x.rs",
        "services/api/a/b",
        "docs/guide.md",
    ] {
        assert!(limited.covers(ok), "{ok}");
    }
    for no in [
        "services/api-old/x.rs",
        "services/apix",
        "services",
        "docs",
        "docs/guide.mdx",
        "README.md",
    ] {
        assert!(!limited.covers(no), "{no}");
    }
    assert!(entry(&["write"], &[]).covers("anything/at/all"));
}

#[test]
fn every_route_has_a_rule_and_an_unknown_one_is_closed() {
    let get = Method::GET;
    let post = Method::POST;
    assert_eq!(need(&get, "/v1/whoami"), Need::Anyone);
    assert_eq!(need(&get, "/v1/log"), Need::Read);
    assert_eq!(need(&post, "/v1/diff"), Need::Read);
    assert_eq!(need(&post, "/v1/objects"), Need::Read);
    assert_eq!(need(&post, "/v1/changesets"), Need::Write);
    assert_eq!(need(&post, "/v1/blobs"), Need::Write);
    assert_eq!(need(&post, "/v1/land"), Need::Land);
    assert_eq!(need(&post, "/v1/refs/{*name}"), Need::Land);
    assert_eq!(need(&get, "/v1/refs/{*name}"), Need::Read);
    // A method or a route nobody wrote a rule for needs a scope nobody has.
    assert_eq!(need(&Method::DELETE, "/v1/refs/{*name}"), Need::Closed);
    assert_eq!(need(&get, "/v1/new-route"), Need::Closed);
    assert_eq!(need(&post, "/v1/log"), Need::Closed);
}

/// Every route the API registers is in the rule table: if a route is added without one, this fails
/// before a request is refused for it. The routes are read from the source that registers them.
#[test]
fn the_api_registers_no_route_without_a_rule() {
    let source = include_str!("../api/mod.rs");
    let mut seen = 0;
    for line in source
        .lines()
        .filter(|line| line.trim_start().starts_with(".route(\""))
    {
        let pattern = line.split('"').nth(1).unwrap();
        for (call, method) in [("get(", Method::GET), ("post(", Method::POST)] {
            if line.contains(&format!(", {call}")) || line.contains(&format!(".{call}")) {
                seen += 1;
                assert_ne!(
                    need(&method, pattern),
                    Need::Closed,
                    "{method} {pattern} has no rule"
                );
            }
        }
    }
    assert!(
        seen >= 20,
        "found only {seen} routes: did the registration move?"
    );
}
